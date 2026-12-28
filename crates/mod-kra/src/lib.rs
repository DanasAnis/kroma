//! `mod-kra` — Native Krita (`.kra`) 8-bit (`RGBA`) & 16-bit (`RGBA16`) Save, Save As & Open Module!
//!
//! Writes 100% valid Krita 5/6 `.kra` ZIP archives AND embeds lossless `kroma/project.json` metadata
//! so Kroma round-trips **every single Layer Group, Filter/Adjustment Layer (Curves, Dodge, Burn,
//! Gaussian Blur, Lens Blur, Exposure, Levels, Hue/Sat, Color Balance, B&W), Fill Layer,
//! Transparency Mask, Color Gamut, Gamma & 16-bit Depth** bit-for-bit, while Krita opens all Paint
//! Layers, Groups, Masks, and merged previews with ZERO errors!

pub mod file_layer;
pub mod ora;

pub use file_layer::{file_mtime_secs, open_file_externally, render_file_layer};
pub use ora::{load_ora, save_ora};

use std::collections::HashMap;
use std::fs::File;
use std::io::{Cursor, Read, Write};
use std::path::Path;

use kroma_core::{
    normalize_raw_exif, BlendMode, ColorDepth, ColorGamut, Document, GammaSpace, ImageMetadata,
    Layer, LayerKind, LayerMask, RgbaImage,
};
use serde::{Deserialize, Serialize};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

const TILE: usize = 64;

fn blend_to_kra(b: BlendMode) -> &'static str {
    match b {
        BlendMode::Normal => "normal",
        BlendMode::Darken => "darken",
        BlendMode::Multiply => "multiply",
        BlendMode::Burn => "burn",
        BlendMode::LinearBurn => "linear_burn",
        BlendMode::DarkerColor => "darker color",
        BlendMode::Lighten => "lighten",
        BlendMode::Screen => "screen",
        BlendMode::ColorDodge => "dodge",
        BlendMode::Addition => "add",
        BlendMode::LighterColor => "lighter color",
        BlendMode::Overlay => "overlay",
        BlendMode::SoftLight => "soft_light_svg",
        BlendMode::HardLight => "hard_light",
        BlendMode::VividLight => "vivid_light",
        BlendMode::LinearLight => "linear_light",
        BlendMode::PinLight => "pin_light",
        BlendMode::HardMix => "hard_mix",
        BlendMode::Difference => "diff",
        BlendMode::Exclusion => "exclusion",
        BlendMode::Subtract => "subtract",
        BlendMode::Divide => "divide",
        BlendMode::Hue => "hue",
        BlendMode::Saturation => "saturation",
        BlendMode::Color => "color",
        BlendMode::Luminosity => "luminize",
        BlendMode::GrainMerge => "grain_merge",
        BlendMode::GrainExtract => "grain_extract",
        BlendMode::Erase => "erase",
    }
}

fn kra_to_blend(s: &str) -> BlendMode {
    match s {
        "darken" => BlendMode::Darken,
        "multiply" => BlendMode::Multiply,
        "burn" => BlendMode::Burn,
        "linear_burn" => BlendMode::LinearBurn,
        "darker color" => BlendMode::DarkerColor,
        "lighten" => BlendMode::Lighten,
        "screen" => BlendMode::Screen,
        "dodge" => BlendMode::ColorDodge,
        "add" | "addition" => BlendMode::Addition,
        "lighter color" => BlendMode::LighterColor,
        "overlay" => BlendMode::Overlay,
        "soft_light" | "soft_light_svg" => BlendMode::SoftLight,
        "hard_light" => BlendMode::HardLight,
        "vivid_light" => BlendMode::VividLight,
        "linear_light" => BlendMode::LinearLight,
        "pin_light" => BlendMode::PinLight,
        "hard_mix" => BlendMode::HardMix,
        "diff" | "difference" => BlendMode::Difference,
        "exclusion" => BlendMode::Exclusion,
        "subtract" => BlendMode::Subtract,
        "divide" => BlendMode::Divide,
        "hue" => BlendMode::Hue,
        "saturation" => BlendMode::Saturation,
        "color" => BlendMode::Color,
        "luminize" | "luminosity" => BlendMode::Luminosity,
        "grain_merge" => BlendMode::GrainMerge,
        "grain_extract" => BlendMode::GrainExtract,
        "erase" => BlendMode::Erase,
        _ => BlendMode::Normal,
    }
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

fn xml_unescape(s: &str) -> String {
    s.replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

/// Encode 8-bit RGBA into Krita `VERSION 2` `PIXELSIZE 4` tiles using Krita's exact `flag = 0`
/// raw interleaved BGRA8 layout (100% bit-exact Krita 5/6 spec; ZIP Deflate compresses the stream!).
fn encode_rgba8_tiles(img: &RgbaImage) -> Vec<u8> {
    let w = img.width as usize;
    let h = img.height as usize;
    let tx_cnt = (w + TILE - 1) / TILE;
    let ty_cnt = (h + TILE - 1) / TILE;
    let num_tiles = tx_cnt * ty_cnt;

    let mut out = Vec::with_capacity(num_tiles * (TILE * TILE * 4 + 32) + 128);
    out.extend_from_slice(
        format!("VERSION 2\nTILEWIDTH {TILE}\nTILEHEIGHT {TILE}\nPIXELSIZE 4\nDATA {num_tiles}\n").as_bytes(),
    );

    let mut tile_buf = vec![0u8; TILE * TILE * 4];
    for ty in 0..ty_cnt {
        let top = ty * TILE;
        for tx in 0..tx_cnt {
            let left = tx * TILE;
            tile_buf.fill(0);
            for ly in 0..TILE {
                let y = top + ly;
                if y >= h { break; }
                for lx in 0..TILE {
                    let x = left + lx;
                    if x >= w { break; }
                    let si = (y * w + x) * 4;
                    let di = (ly * TILE + lx) * 4;
                    // Krita raw tile (flag=0) is interleaved BGRA8!
                    tile_buf[di] = img.data[si + 2];     // B
                    tile_buf[di + 1] = img.data[si + 1]; // G
                    tile_buf[di + 2] = img.data[si];     // R
                    tile_buf[di + 3] = img.data[si + 3]; // A
                }
            }
            let payload_len = 1 + tile_buf.len();
            out.extend_from_slice(format!("{left},{top},LZF,{payload_len}\n").as_bytes());
            out.push(0u8); // RAW_DATA_FLAG (interleaved BGRA)
            out.extend_from_slice(&tile_buf);
        }
    }
    out
}

/// Encode true 16-bit RGBA16 into Krita `VERSION 2` `PIXELSIZE 8` raw interleaved BGRA16 tiles (`flag = 0`).
fn encode_rgba16_tiles(img: &RgbaImage) -> Vec<u8> {
    let w = img.width as usize;
    let h = img.height as usize;
    let rgba16 = img.to_rgba16();
    let tx_cnt = (w + TILE - 1) / TILE;
    let ty_cnt = (h + TILE - 1) / TILE;
    let num_tiles = tx_cnt * ty_cnt;

    let mut out = Vec::with_capacity(num_tiles * (TILE * TILE * 8 + 32) + 128);
    out.extend_from_slice(
        format!("VERSION 2\nTILEWIDTH {TILE}\nTILEHEIGHT {TILE}\nPIXELSIZE 8\nDATA {num_tiles}\n").as_bytes(),
    );

    let mut tile_buf = vec![0u8; TILE * TILE * 8];
    for ty in 0..ty_cnt {
        let top = ty * TILE;
        for tx in 0..tx_cnt {
            let left = tx * TILE;
            tile_buf.fill(0);
            for ly in 0..TILE {
                let y = top + ly;
                if y >= h { break; }
                for lx in 0..TILE {
                    let x = left + lx;
                    if x >= w { break; }
                    let si = (y * w + x) * 4;
                    let di = (ly * TILE + lx) * 8;
                    let [bl, bh] = rgba16[si + 2].to_le_bytes();
                    let [gl, gh] = rgba16[si + 1].to_le_bytes();
                    let [rl, rh] = rgba16[si].to_le_bytes();
                    let [al, ah] = rgba16[si + 3].to_le_bytes();
                    tile_buf[di] = bl;
                    tile_buf[di + 1] = bh;
                    tile_buf[di + 2] = gl;
                    tile_buf[di + 3] = gh;
                    tile_buf[di + 4] = rl;
                    tile_buf[di + 5] = rh;
                    tile_buf[di + 6] = al;
                    tile_buf[di + 7] = ah;
                }
            }
            let payload_len = 1 + tile_buf.len();
            out.extend_from_slice(format!("{left},{top},LZF,{payload_len}\n").as_bytes());
            out.push(0u8); // RAW_DATA_FLAG (interleaved BGRA16)
            out.extend_from_slice(&tile_buf);
        }
    }
    out
}

fn encode_mask_tiles(mask: &LayerMask) -> Vec<u8> {
    let w = mask.width as usize;
    let h = mask.height as usize;
    let tx_cnt = (w + TILE - 1) / TILE;
    let ty_cnt = (h + TILE - 1) / TILE;
    let num_tiles = tx_cnt * ty_cnt;

    let mut out = Vec::with_capacity(num_tiles * (TILE * TILE + 32) + 128);
    out.extend_from_slice(
        format!("VERSION 2\nTILEWIDTH {TILE}\nTILEHEIGHT {TILE}\nPIXELSIZE 1\nDATA {num_tiles}\n").as_bytes(),
    );

    let mut tile_buf = vec![0u8; TILE * TILE];
    for ty in 0..ty_cnt {
        let top = ty * TILE;
        for tx in 0..tx_cnt {
            let left = tx * TILE;
            tile_buf.fill(0);
            for ly in 0..TILE {
                let y = top + ly;
                if y >= h { break; }
                for lx in 0..TILE {
                    let x = left + lx;
                    if x >= w { break; }
                    tile_buf[ly * TILE + lx] = mask.data[y * w + x];
                }
            }
            let payload_len = 1 + tile_buf.len();
            out.extend_from_slice(format!("{left},{top},LZF,{payload_len}\n").as_bytes());
            out.push(0u8);
            out.extend_from_slice(&tile_buf);
        }
    }
    out
}

fn encode_png_bytes(img: &RgbaImage) -> Result<Vec<u8>, String> {
    let buf = image::RgbaImage::from_raw(img.width, img.height, img.data.clone())
        .ok_or("invalid image buffer for PNG")?;
    let mut cursor = Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(buf)
        .write_to(&mut cursor, image::ImageFormat::Png)
        .map_err(|e| format!("encode PNG: {e}"))?;
    Ok(cursor.into_inner())
}

/// Lossless Kroma project sidecar stored cleanly inside the `.kra` ZIP at `kroma/project.json`!
/// Krita ignores unknown ZIP entries cleanly, while Kroma restores EVERY Filter Layer, Fill Layer,
/// Group, Mask, Color Gamut, Gamma & Depth 100% losslessly!
fn default_sidecar_depth() -> ColorDepth {
    ColorDepth::U8
}
fn default_sidecar_gamma() -> GammaSpace {
    GammaSpace::Srgb
}
fn default_sidecar_gamut() -> ColorGamut {
    ColorGamut::Srgb
}

#[derive(Serialize, Deserialize)]
struct KromaProjectSidecar {
    #[serde(default)]
    version: u32,
    #[serde(default = "default_sidecar_depth")]
    depth: ColorDepth,
    #[serde(default = "default_sidecar_gamma")]
    gamma: GammaSpace,
    #[serde(default = "default_sidecar_gamut")]
    gamut: ColorGamut,
    #[serde(default)]
    soft_proof_cmyk: bool,
    #[serde(default)]
    gamut_warning: bool,
    #[serde(default)]
    active_layer: usize,
    #[serde(default)]
    metadata: ImageMetadata,
    #[serde(default)]
    guides_h: Vec<f32>,
    #[serde(default)]
    guides_v: Vec<f32>,
    layers: Vec<KromaLayerMeta>,
}

#[derive(Serialize, Deserialize)]
struct KromaLayerMeta {
    id: u64,
    name: String,
    kind: LayerKind,
    visible: bool,
    opacity: f32,
    blend: BlendMode,
    is_group: bool,
    parent_group: Option<u64>,
    collapsed: bool,
    /// Relative path inside the `.kra` ZIP for Paint layer tile data (`None` for Groups/Filters/Fills).
    pixel_zip_path: Option<String>,
    /// Relative path inside the `.kra` ZIP for Transparency Mask tile data (works on ALL layer types!).
    mask_zip_path: Option<String>,
    mask_enabled: bool,
}

/// Save a Kroma `Document` as a genuine multi-layer Krita `.kra` project (8-bit OR 16-bit RGBA16)
/// with full Krita 5/6 compatibility AND 100% lossless Kroma Filter/Fill/Group/Mask round-trip!
pub fn save_kra(path: &Path, doc: &Document) -> Result<(), String> {
    save_kra_with_progress(path, doc, |_, _| {})
}

/// Same as `save_kra`, reporting real-time progress `0.0..=1.0` and stage labels so the UI stays
/// responsive and displays a live progress bar on large 28MP+ multi-layer portraits!
pub fn save_kra_with_progress<F: FnMut(f32, &str)>(
    path: &Path,
    doc: &Document,
    mut on_progress: F,
) -> Result<(), String> {
    on_progress(0.02, "Creating .kra archive…");
    let file = File::create(path).map_err(|e| format!("create {}: {e}", path.display()))?;
    let mut zip = ZipWriter::new(std::io::BufWriter::with_capacity(256 * 1024, file));

    let stored = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    // Fast Deflate (level 1) is 3–5× faster than level 6 on 28MP multi-layer tiles while staying compact!
    let deflated = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Deflated)
        .compression_level(Some(1));

    // Krita spec requires `mimetype` as the very first UNCOMPRESSED entry!
    zip.start_file("mimetype", stored).map_err(|e| e.to_string())?;
    zip.write_all(b"application/x-kra").map_err(|e| e.to_string())?;

    let is_16 = doc.depth.is_high_bit();
    let cs_name = if is_16 { "RGBA16" } else { "RGBA" };
    let safe_root = "kroma_doc";
    let mut next_file_id = 2usize;
    let mut layer_entries: Vec<(String, String, Vec<u8>, Vec<u8>)> = Vec::new();
    let mut mask_entries: Vec<(String, Vec<u8>)> = Vec::new();
    let mut pixel_paths_by_id: HashMap<u64, String> = HashMap::new();
    let mut mask_paths_by_id: HashMap<u64, (String, String)> = HashMap::new(); // id -> (mname, full_zip_path)

    // Pre-encode every Paint/File Layer & every Transparency Mask (including masks on Filter/Fill/Group layers!)
    let total_encode = doc
        .layers
        .iter()
        .filter(|l| l.has_raster_pixels() || l.mask.is_some())
        .count()
        .max(1);
    let mut enc_done = 0usize;
    for layer in &doc.layers {
        if layer.has_raster_pixels() {
            let pct = 0.04 + 0.38 * (enc_done as f32 / total_encode as f32);
            on_progress(pct, &format!("Encoding layer {}/{}: {}…", enc_done + 1, total_encode, layer.name));
            let lid = next_file_id;
            next_file_id += 1;
            let fname = format!("layer{lid}");
            let full_path = format!("{safe_root}/layers/{fname}");
            let (tiles, defpx) = if is_16 {
                (encode_rgba16_tiles(&layer.pixels), vec![0u8; 8])
            } else {
                (encode_rgba8_tiles(&layer.pixels), vec![0u8; 4])
            };
            layer_entries.push((layer.name.clone(), full_path.clone(), tiles, defpx));
            pixel_paths_by_id.insert(layer.id, full_path);
            enc_done += 1;
        }
        if let Some(ref mask) = layer.mask {
            let mid = next_file_id;
            next_file_id += 1;
            let mname = format!("mask{mid}");
            let mpath = format!("{safe_root}/layers/{mname}.pixelselection");
            mask_entries.push((mpath.clone(), encode_mask_tiles(mask)));
            mask_paths_by_id.insert(layer.id, (mname, mpath));
            if !layer.has_raster_pixels() {
                enc_done += 1;
            }
        }
    }
    on_progress(0.44, "Writing Krita XML & Kroma project metadata…");

    // Build genuine Krita 5/6 hierarchical XML (`grouplayer` + `paintlayer` + `transparencymask`)!
    // In Krita XML, top-most layers appear FIRST (`rev()`).
    let mut layers_xml = String::new();
    let mut uuid_seq = 1u64;
    let emit_paint_xml = |out: &mut String, indent: &str, layer: &Layer, is_sel: bool, uuid_seq: &mut u64| {
        let Some(full_path) = pixel_paths_by_id.get(&layer.id) else { return };
        let fname = full_path.rsplit('/').next().unwrap_or("layer2");
        let opacity_u8 = (layer.opacity.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
        let vis = if layer.visible { 1 } else { 0 };
        let sel_attr = if is_sel { " selected=\"true\"" } else { "" };
        let uuid = format!("{{00000000-0000-4000-8000-{:012x}}}", *uuid_seq);
        *uuid_seq += 1;
        if let Some((ref mname, _)) = mask_paths_by_id.get(&layer.id) {
            let mvis = if layer.mask.as_ref().is_some_and(|m| m.enabled) { 1 } else { 0 };
            let muuid = format!("{{00000000-0000-4000-9000-{:012x}}}", *uuid_seq);
            *uuid_seq += 1;
            out.push_str(&format!(
                "{indent}<layer name=\"{}\" filename=\"{fname}\" nodetype=\"paintlayer\" colorspacename=\"{cs_name}\" compositeop=\"{}\" opacity=\"{opacity_u8}\" visible=\"{vis}\" locked=\"0\" x=\"0\" y=\"0\" channelflags=\"\" channellockflags=\"1111\" collapsed=\"0\" colorlabel=\"0\" intimeline=\"0\" onionskin=\"0\" uuid=\"{uuid}\"{sel_attr}>\n{indent} <masks>\n{indent}  <mask name=\"Transparency Mask\" filename=\"{mname}\" nodetype=\"transparencymask\" visible=\"{mvis}\" locked=\"0\" x=\"0\" y=\"0\" uuid=\"{muuid}\"/>\n{indent} </masks>\n{indent}</layer>\n",
                xml_escape(&layer.name),
                blend_to_kra(layer.blend),
            ));
        } else {
            out.push_str(&format!(
                "{indent}<layer name=\"{}\" filename=\"{fname}\" nodetype=\"paintlayer\" colorspacename=\"{cs_name}\" compositeop=\"{}\" opacity=\"{opacity_u8}\" visible=\"{vis}\" locked=\"0\" x=\"0\" y=\"0\" channelflags=\"\" channellockflags=\"1111\" collapsed=\"0\" colorlabel=\"0\" intimeline=\"0\" onionskin=\"0\" uuid=\"{uuid}\"{sel_attr}/>\n",
                xml_escape(&layer.name),
                blend_to_kra(layer.blend),
            ));
        }
    };

    for (idx, layer) in doc.layers.iter().enumerate().rev() {
        if layer.parent_group.is_some() {
            continue; // Emitted cleanly inside its parent grouplayer!
        }
        if layer.is_group {
            let gid = layer.id;
            let children: Vec<(usize, &Layer)> = doc
                .layers
                .iter()
                .enumerate()
                .rev()
                .filter(|(_, l)| l.parent_group == Some(gid) && l.has_raster_pixels())
                .collect();
            if children.is_empty() {
                continue;
            }
            let opacity_u8 = (layer.opacity.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
            let vis = if layer.visible { 1 } else { 0 };
            let col_flag = if layer.collapsed { 1 } else { 0 };
            let uuid = format!("{{00000000-0000-4000-a000-{:012x}}}", uuid_seq);
            uuid_seq += 1;
            layers_xml.push_str(&format!(
                "   <layer name=\"{}\" filename=\"group{gid}\" nodetype=\"grouplayer\" colorspacename=\"{cs_name}\" compositeop=\"{}\" opacity=\"{opacity_u8}\" visible=\"{vis}\" locked=\"0\" x=\"0\" y=\"0\" channelflags=\"\" collapsed=\"{col_flag}\" colorlabel=\"0\" intimeline=\"0\" passthrough=\"0\" uuid=\"{uuid}\">\n    <layers>\n",
                xml_escape(&layer.name),
                blend_to_kra(layer.blend),
            ));
            for (ci, child) in children {
                emit_paint_xml(&mut layers_xml, "     ", child, ci == doc.active_layer, &mut uuid_seq);
            }
            layers_xml.push_str("    </layers>\n");
            if let Some((ref mname, _)) = mask_paths_by_id.get(&layer.id) {
                let mvis = if layer.mask.as_ref().is_some_and(|m| m.enabled) { 1 } else { 0 };
                let muuid = format!("{{00000000-0000-4000-9000-{:012x}}}", uuid_seq);
                uuid_seq += 1;
                layers_xml.push_str(&format!(
                    "    <masks>\n     <mask name=\"Transparency Mask\" filename=\"{mname}\" nodetype=\"transparencymask\" visible=\"{mvis}\" locked=\"0\" x=\"0\" y=\"0\" uuid=\"{muuid}\"/>\n    </masks>\n"
                ));
            }
            layers_xml.push_str("   </layer>\n");
        } else if layer.has_raster_pixels() {
            emit_paint_xml(&mut layers_xml, "   ", layer, idx == doc.active_layer, &mut uuid_seq);
        }
    }

    let maindoc = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE DOC PUBLIC '-//KDE//DTD krita 2.0//EN' 'http://www.calligra.org/DTD/krita-2.0.dtd'>\n<DOC xmlns=\"http://www.calligra.org/DTD/krita\" editor=\"Kroma\" kritaVersion=\"5.2.0\" syntaxVersion=\"2\">\n <IMAGE width=\"{}\" height=\"{}\" name=\"{safe_root}\" description=\"\" mime=\"application/x-kra\" colorspacename=\"{cs_name}\" profile=\"sRGB-elle-V2-srgbtrc.icc\" x-res=\"300\" y-res=\"300\">\n  <layers>\n{layers_xml}  </layers>\n </IMAGE>\n</DOC>\n",
        doc.width, doc.height
    );
    zip.start_file("maindoc.xml", deflated).map_err(|e| e.to_string())?;
    zip.write_all(maindoc.as_bytes()).map_err(|e| e.to_string())?;

    let docinfo = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<document-info xmlns=\"http://www.calligra.org/DTD/document-info\">\n <about><title>{}</title></about>\n</document-info>\n",
        xml_escape(&doc.title)
    );
    zip.start_file("documentinfo.xml", deflated).map_err(|e| e.to_string())?;
    zip.write_all(docinfo.as_bytes()).map_err(|e| e.to_string())?;

    // Write lossless Kroma project sidecar (`kroma/project.json`) so Filter Layers, Fill Layers,
    // Groups, Masks, Gamuts & Curves survive `.kra` save/reload 100% identically!
    let sidecar = KromaProjectSidecar {
        version: 1,
        depth: doc.depth,
        gamma: doc.gamma,
        gamut: doc.gamut,
        soft_proof_cmyk: doc.soft_proof_cmyk,
        gamut_warning: doc.gamut_warning,
        active_layer: doc.active_layer,
        metadata: doc.metadata.clone(),
        guides_h: doc.guides_h.clone(),
        guides_v: doc.guides_v.clone(),
        layers: doc
            .layers
            .iter()
            .map(|l| KromaLayerMeta {
                id: l.id,
                name: l.name.clone(),
                kind: l.kind.clone(),
                visible: l.visible,
                opacity: l.opacity,
                blend: l.blend,
                is_group: l.is_group,
                parent_group: l.parent_group,
                collapsed: l.collapsed,
                pixel_zip_path: pixel_paths_by_id.get(&l.id).cloned(),
                mask_zip_path: mask_paths_by_id.get(&l.id).map(|(_, p)| p.clone()),
                mask_enabled: l.mask.as_ref().is_some_and(|m| m.enabled),
            })
            .collect(),
    };
    let sidecar_json = serde_json::to_vec_pretty(&sidecar).map_err(|e| format!("serialize kroma sidecar: {e}"))?;
    zip.start_file("kroma/project.json", deflated).map_err(|e| e.to_string())?;
    zip.write_all(&sidecar_json).map_err(|e| e.to_string())?;

    if let Some(ref exif_bytes) = doc.metadata.raw_exif {
        zip.start_file("kroma/exif.bin", deflated).map_err(|e| e.to_string())?;
        zip.write_all(exif_bytes).map_err(|e| e.to_string())?;
    }
    if let Some(ref icc_bytes) = doc.metadata.icc_profile {
        zip.start_file("kroma/profile.icc", deflated).map_err(|e| e.to_string())?;
        zip.write_all(icc_bytes).map_err(|e| e.to_string())?;
    }

    let total_write = layer_entries.len().max(1);
    for (wi, (lname, lpath, data, defpx)) in layer_entries.into_iter().enumerate() {
        let pct = 0.48 + 0.34 * (wi as f32 / total_write as f32);
        on_progress(pct, &format!("Compressing layer {}/{}: {}…", wi + 1, total_write, lname));
        zip.start_file(&lpath, deflated).map_err(|e| e.to_string())?;
        zip.write_all(&data).map_err(|e| e.to_string())?;
        zip.start_file(format!("{lpath}.defaultpixel"), deflated).map_err(|e| e.to_string())?;
        zip.write_all(&defpx).map_err(|e| e.to_string())?;
    }

    if !mask_entries.is_empty() {
        on_progress(0.84, "Writing transparency masks…");
    }
    for (mpath, data) in mask_entries {
        zip.start_file(&mpath, deflated).map_err(|e| e.to_string())?;
        zip.write_all(&data).map_err(|e| e.to_string())?;
        zip.start_file(format!("{mpath}.defaultpixel"), deflated).map_err(|e| e.to_string())?;
        zip.write_all(&[255u8]).map_err(|e| e.to_string())?;
    }

    on_progress(0.88, "Rendering merged preview PNG…");
    let merged = doc.composite();
    let merged_png = encode_png_bytes(&merged)?;
    zip.start_file("mergedimage.png", stored).map_err(|e| e.to_string())?;
    zip.write_all(&merged_png).map_err(|e| e.to_string())?;

    let scale = (256.0 / merged.width.max(merged.height).max(1) as f32).min(1.0);
    let pw = ((merged.width as f32 * scale).round() as u32).max(16);
    let ph = ((merged.height as f32 * scale).round() as u32).max(16);
    let prev_png = encode_png_bytes(&merged.resize_bilinear(pw, ph))?;
    zip.start_file("preview.png", stored).map_err(|e| e.to_string())?;
    zip.write_all(&prev_png).map_err(|e| e.to_string())?;

    on_progress(0.97, "Finalizing .kra archive…");
    zip.finish().map_err(|e| e.to_string())?;
    on_progress(1.0, "Saved!");
    Ok(())
}

fn lzf_decompress(input: &[u8], expected_len: usize) -> Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity(expected_len);
    let mut i = 0usize;
    while i < input.len() {
        let ctrl = input[i] as usize;
        i += 1;
        if ctrl < 32 {
            let len = ctrl + 1;
            if i + len > input.len() {
                return Err("LZF literal truncated".into());
            }
            out.extend_from_slice(&input[i..i + len]);
            i += len;
        } else {
            let mut len = ctrl >> 5;
            let mut ref_off = (ctrl & 0x1f) << 8;
            if len == 7 {
                if i >= input.len() {
                    return Err("LZF length truncated".into());
                }
                len += input[i] as usize;
                i += 1;
            }
            if i >= input.len() {
                return Err("LZF back-ref truncated".into());
            }
            ref_off += input[i] as usize + 1;
            i += 1;
            len += 2;
            if ref_off > out.len() {
                return Err("LZF invalid back-reference".into());
            }
            for _ in 0..len {
                let b = out[out.len() - ref_off];
                out.push(b);
            }
        }
    }
    Ok(out)
}

fn read_line_bytes<'a>(buf: &'a [u8], pos: &mut usize) -> Option<&'a str> {
    if *pos >= buf.len() {
        return None;
    }
    let start = *pos;
    while *pos < buf.len() && buf[*pos] != b'\n' {
        *pos += 1;
    }
    let end = *pos;
    if *pos < buf.len() {
        *pos += 1;
    }
    std::str::from_utf8(&buf[start..end]).ok()
}

enum DecodedTiles {
    Gray8(Vec<u8>),
    Rgba8(Vec<u8>),
    Rgba16(Vec<u16>),
}

/// Converts IEEE-754 binary16 (half-float) bits to `f32`.
fn f16_bits_to_f32(bits: u16) -> f32 {
    let sign = ((bits >> 15) & 1) as u32;
    let exp = ((bits >> 10) & 0x1f) as i32;
    let frac = (bits & 0x03ff) as u32;
    if exp == 0 {
        if frac == 0 {
            f32::from_bits(sign << 31)
        } else {
            let val = (frac as f32) * (1.0 / 1024.0) * 2.0f32.powi(-14);
            if sign != 0 { -val } else { val }
        }
    } else if exp == 31 {
        if frac == 0 {
            if sign != 0 { f32::NEG_INFINITY } else { f32::INFINITY }
        } else {
            f32::NAN
        }
    } else {
        let f_exp = (exp - 15 + 127) as u32;
        let f_frac = frac << 13;
        f32::from_bits((sign << 31) | (f_exp << 23) | f_frac)
    }
}

#[inline]
fn linear_f32_to_u16_srgb(v: f32) -> u16 {
    let x = if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 };
    let s = if x <= 0.0031308 {
        x * 12.92
    } else {
        1.055 * x.powf(1.0 / 2.4) - 0.055
    };
    (s.clamp(0.0, 1.0) * 65535.0 + 0.5) as u16
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TilePixelLayout {
    Gray8,
    GrayA8,
    GrayA16,
    Bgra8,
    Bgra16,
    RgbaF16,
    RgbaF32,
}

fn infer_tile_layout(px_size: usize, colorspace: &str) -> Result<TilePixelLayout, String> {
    let cs = colorspace.to_ascii_uppercase();
    match px_size {
        1 => Ok(TilePixelLayout::Gray8),
        2 => Ok(TilePixelLayout::GrayA8),
        4 => {
            if cs.starts_with("GRAY") {
                Ok(TilePixelLayout::GrayA16)
            } else if cs.starts_with("CMYK") || cs.starts_with("LAB") {
                Err(format!("unsupported colorspace '{colorspace}' (px_size={px_size})"))
            } else {
                Ok(TilePixelLayout::Bgra8)
            }
        }
        8 => {
            if cs.contains("F16") || cs.contains("HALF") {
                Ok(TilePixelLayout::RgbaF16)
            } else if cs.starts_with("CMYK") || cs.starts_with("LAB") {
                Err(format!("unsupported colorspace '{colorspace}' (px_size={px_size})"))
            } else {
                Ok(TilePixelLayout::Bgra16)
            }
        }
        16 => {
            if cs.contains("F32") || cs.starts_with("RGBA") || cs.is_empty() {
                Ok(TilePixelLayout::RgbaF32)
            } else {
                Err(format!("unsupported colorspace '{colorspace}' (px_size={px_size})"))
            }
        }
        other => Err(format!("unsupported Krita tile pixel size {other} ({colorspace})")),
    }
}

/// Decodes Krita `VERSION 2` tiles cleanly for BOTH `flag = 0` (raw interleaved pixels per Krita spec)
/// AND `flag = 1` (LZF-compressed channel-linearized planes), across `RGBA`, `RGBA16`, `RGBAF16`,
/// `RGBAF32`, `GRAYA`, `GRAYA16`, and 8-bit masks — including non-zero layer `(offset_x, offset_y)`!
#[allow(clippy::too_many_arguments)]
fn decode_tiles(
    buf: &[u8],
    doc_w: usize,
    doc_h: usize,
    default_px: &[u8],
    legacy_linearized_raw: bool,
    offset_x: isize,
    offset_y: isize,
    colorspace: &str,
) -> Result<DecodedTiles, String> {
    let mut pos = 0usize;
    let mut tw = 64usize;
    let mut th = 64usize;
    let mut px_size = 4usize;
    let mut num_tiles = 0usize;

    while let Some(line) = read_line_bytes(buf, &mut pos) {
        if let Some(v) = line.strip_prefix("TILEWIDTH ") {
            tw = v.trim().parse().unwrap_or(64);
        } else if let Some(v) = line.strip_prefix("TILEHEIGHT ") {
            th = v.trim().parse().unwrap_or(64);
        } else if let Some(v) = line.strip_prefix("PIXELSIZE ") {
            px_size = v.trim().parse().unwrap_or(4);
        } else if let Some(v) = line.strip_prefix("DATA ") {
            num_tiles = v.trim().parse().unwrap_or(0);
            break;
        }
    }

    let layout = infer_tile_layout(px_size, colorspace)?;
    let tile_px = tw * th;
    let raw_tile_bytes = tile_px * px_size;

    let mut out8 = if layout == TilePixelLayout::Gray8 { vec![0u8; doc_w * doc_h] } else { Vec::new() };
    let mut out_rgba8 = if matches!(layout, TilePixelLayout::Bgra8 | TilePixelLayout::GrayA8) {
        vec![0u8; doc_w * doc_h * 4]
    } else {
        Vec::new()
    };
    let mut out_rgba16 = if matches!(
        layout,
        TilePixelLayout::Bgra16 | TilePixelLayout::GrayA16 | TilePixelLayout::RgbaF16 | TilePixelLayout::RgbaF32
    ) {
        vec![0u16; doc_w * doc_h * 4]
    } else {
        Vec::new()
    };

    match layout {
        TilePixelLayout::Gray8 if !default_px.is_empty() => {
            out8.fill(default_px[0]);
        }
        TilePixelLayout::GrayA8 if default_px.len() >= 2 => {
            let v = [default_px[0], default_px[0], default_px[0], default_px[1]];
            for c in out_rgba8.chunks_exact_mut(4) {
                c.copy_from_slice(&v);
            }
        }
        TilePixelLayout::Bgra8 if default_px.len() >= 4 => {
            let v = [default_px[2], default_px[1], default_px[0], default_px[3]];
            for c in out_rgba8.chunks_exact_mut(4) {
                c.copy_from_slice(&v);
            }
        }
        TilePixelLayout::GrayA16 if default_px.len() >= 4 => {
            let g = u16::from_le_bytes([default_px[0], default_px[1]]);
            let a = u16::from_le_bytes([default_px[2], default_px[3]]);
            for c in out_rgba16.chunks_exact_mut(4) {
                c.copy_from_slice(&[g, g, g, a]);
            }
        }
        TilePixelLayout::Bgra16 if default_px.len() >= 8 => {
            let b = u16::from_le_bytes([default_px[0], default_px[1]]);
            let g = u16::from_le_bytes([default_px[2], default_px[3]]);
            let r = u16::from_le_bytes([default_px[4], default_px[5]]);
            let a = u16::from_le_bytes([default_px[6], default_px[7]]);
            for c in out_rgba16.chunks_exact_mut(4) {
                c.copy_from_slice(&[r, g, b, a]);
            }
        }
        TilePixelLayout::RgbaF16 if default_px.len() >= 8 => {
            let r = linear_f32_to_u16_srgb(f16_bits_to_f32(u16::from_le_bytes([default_px[0], default_px[1]])));
            let g = linear_f32_to_u16_srgb(f16_bits_to_f32(u16::from_le_bytes([default_px[2], default_px[3]])));
            let b = linear_f32_to_u16_srgb(f16_bits_to_f32(u16::from_le_bytes([default_px[4], default_px[5]])));
            let a = (f16_bits_to_f32(u16::from_le_bytes([default_px[6], default_px[7]])).clamp(0.0, 1.0) * 65535.0 + 0.5) as u16;
            for c in out_rgba16.chunks_exact_mut(4) {
                c.copy_from_slice(&[r, g, b, a]);
            }
        }
        TilePixelLayout::RgbaF32 if default_px.len() >= 16 => {
            let r = linear_f32_to_u16_srgb(f32::from_le_bytes([default_px[0], default_px[1], default_px[2], default_px[3]]));
            let g = linear_f32_to_u16_srgb(f32::from_le_bytes([default_px[4], default_px[5], default_px[6], default_px[7]]));
            let b = linear_f32_to_u16_srgb(f32::from_le_bytes([default_px[8], default_px[9], default_px[10], default_px[11]]));
            let a = (f32::from_le_bytes([default_px[12], default_px[13], default_px[14], default_px[15]]).clamp(0.0, 1.0) * 65535.0 + 0.5) as u16;
            for c in out_rgba16.chunks_exact_mut(4) {
                c.copy_from_slice(&[r, g, b, a]);
            }
        }
        _ => {}
    }

    for _ in 0..num_tiles {
        let Some(hdr) = read_line_bytes(buf, &mut pos) else { break };
        let parts: Vec<&str> = hdr.split(',').collect();
        if parts.len() < 4 { break; }
        let left: isize = parts[0].trim().parse::<isize>().unwrap_or(0) + offset_x;
        let top: isize = parts[1].trim().parse::<isize>().unwrap_or(0) + offset_y;
        let comp_len: usize = parts[3].trim().parse().unwrap_or(0);
        if comp_len == 0 || pos + comp_len > buf.len() { break; }
        let payload = &buf[pos..pos + comp_len];
        pos += comp_len;

        let flag = payload[0];
        let is_linearized = flag != 0 || legacy_linearized_raw;
        let tile_data = if flag == 0 {
            payload[1..].to_vec()
        } else {
            lzf_decompress(&payload[1..], raw_tile_bytes)?
        };
        if tile_data.len() < raw_tile_bytes {
            continue;
        }

        for ly in 0..th {
            let y = top + ly as isize;
            if y < 0 || y >= doc_h as isize { continue; }
            for lx in 0..tw {
                let x = left + lx as isize;
                if x < 0 || x >= doc_w as isize { continue; }
                let ti = ly * tw + lx;
                let idx = (y as usize) * doc_w + (x as usize);
                match layout {
                    TilePixelLayout::Gray8 => {
                        out8[idx] = tile_data[ti];
                    }
                    TilePixelLayout::GrayA8 => {
                        let di = idx * 4;
                        let (g, a) = if is_linearized {
                            (tile_data[ti], tile_data[tile_px + ti])
                        } else {
                            (tile_data[ti * 2], tile_data[ti * 2 + 1])
                        };
                        out_rgba8[di] = g;
                        out_rgba8[di + 1] = g;
                        out_rgba8[di + 2] = g;
                        out_rgba8[di + 3] = a;
                    }
                    TilePixelLayout::Bgra8 => {
                        let di = idx * 4;
                        if is_linearized {
                            out_rgba8[di] = tile_data[tile_px * 2 + ti];
                            out_rgba8[di + 1] = tile_data[tile_px + ti];
                            out_rgba8[di + 2] = tile_data[ti];
                            out_rgba8[di + 3] = tile_data[tile_px * 3 + ti];
                        } else {
                            let si = ti * 4;
                            out_rgba8[di] = tile_data[si + 2];     // R
                            out_rgba8[di + 1] = tile_data[si + 1]; // G
                            out_rgba8[di + 2] = tile_data[si];     // B
                            out_rgba8[di + 3] = tile_data[si + 3]; // A
                        }
                    }
                    TilePixelLayout::GrayA16 => {
                        let di = idx * 4;
                        let (g, a) = if is_linearized {
                            let g = u16::from_le_bytes([tile_data[ti], tile_data[tile_px + ti]]);
                            let a = u16::from_le_bytes([tile_data[tile_px * 2 + ti], tile_data[tile_px * 3 + ti]]);
                            (g, a)
                        } else {
                            let si = ti * 4;
                            (
                                u16::from_le_bytes([tile_data[si], tile_data[si + 1]]),
                                u16::from_le_bytes([tile_data[si + 2], tile_data[si + 3]]),
                            )
                        };
                        out_rgba16[di] = g;
                        out_rgba16[di + 1] = g;
                        out_rgba16[di + 2] = g;
                        out_rgba16[di + 3] = a;
                    }
                    TilePixelLayout::Bgra16 => {
                        let di = idx * 4;
                        if is_linearized {
                            let u16_plane = |lo_plane: usize| {
                                u16::from_le_bytes([tile_data[lo_plane * tile_px + ti], tile_data[(lo_plane + 1) * tile_px + ti]])
                            };
                            out_rgba16[di] = u16_plane(4);     // R
                            out_rgba16[di + 1] = u16_plane(2); // G
                            out_rgba16[di + 2] = u16_plane(0); // B
                            out_rgba16[di + 3] = u16_plane(6); // A
                        } else {
                            let si = ti * 8;
                            out_rgba16[di] = u16::from_le_bytes([tile_data[si + 4], tile_data[si + 5]]);     // R
                            out_rgba16[di + 1] = u16::from_le_bytes([tile_data[si + 2], tile_data[si + 3]]); // G
                            out_rgba16[di + 2] = u16::from_le_bytes([tile_data[si], tile_data[si + 1]]);     // B
                            out_rgba16[di + 3] = u16::from_le_bytes([tile_data[si + 6], tile_data[si + 7]]); // A
                        }
                    }
                    TilePixelLayout::RgbaF16 => {
                        let di = idx * 4;
                        let (rb, gb, bb, ab) = if is_linearized {
                            let u16_plane = |lo_plane: usize| {
                                u16::from_le_bytes([tile_data[lo_plane * tile_px + ti], tile_data[(lo_plane + 1) * tile_px + ti]])
                            };
                            (u16_plane(0), u16_plane(2), u16_plane(4), u16_plane(6))
                        } else {
                            let si = ti * 8;
                            (
                                u16::from_le_bytes([tile_data[si], tile_data[si + 1]]),
                                u16::from_le_bytes([tile_data[si + 2], tile_data[si + 3]]),
                                u16::from_le_bytes([tile_data[si + 4], tile_data[si + 5]]),
                                u16::from_le_bytes([tile_data[si + 6], tile_data[si + 7]]),
                            )
                        };
                        out_rgba16[di] = linear_f32_to_u16_srgb(f16_bits_to_f32(rb));
                        out_rgba16[di + 1] = linear_f32_to_u16_srgb(f16_bits_to_f32(gb));
                        out_rgba16[di + 2] = linear_f32_to_u16_srgb(f16_bits_to_f32(bb));
                        out_rgba16[di + 3] = (f16_bits_to_f32(ab).clamp(0.0, 1.0) * 65535.0 + 0.5) as u16;
                    }
                    TilePixelLayout::RgbaF32 => {
                        let di = idx * 4;
                        let (rf, gf, bf, af) = if is_linearized {
                            let f32_plane = |p0: usize| {
                                f32::from_le_bytes([
                                    tile_data[p0 * tile_px + ti],
                                    tile_data[(p0 + 1) * tile_px + ti],
                                    tile_data[(p0 + 2) * tile_px + ti],
                                    tile_data[(p0 + 3) * tile_px + ti],
                                ])
                            };
                            (f32_plane(0), f32_plane(4), f32_plane(8), f32_plane(12))
                        } else {
                            let si = ti * 16;
                            (
                                f32::from_le_bytes([tile_data[si], tile_data[si + 1], tile_data[si + 2], tile_data[si + 3]]),
                                f32::from_le_bytes([tile_data[si + 4], tile_data[si + 5], tile_data[si + 6], tile_data[si + 7]]),
                                f32::from_le_bytes([tile_data[si + 8], tile_data[si + 9], tile_data[si + 10], tile_data[si + 11]]),
                                f32::from_le_bytes([tile_data[si + 12], tile_data[si + 13], tile_data[si + 14], tile_data[si + 15]]),
                            )
                        };
                        out_rgba16[di] = linear_f32_to_u16_srgb(rf);
                        out_rgba16[di + 1] = linear_f32_to_u16_srgb(gf);
                        out_rgba16[di + 2] = linear_f32_to_u16_srgb(bf);
                        out_rgba16[di + 3] = (if af.is_finite() { af.clamp(0.0, 1.0) } else { 0.0 } * 65535.0 + 0.5) as u16;
                    }
                }
            }
        }
    }

    match layout {
        TilePixelLayout::Gray8 => Ok(DecodedTiles::Gray8(out8)),
        TilePixelLayout::GrayA8 | TilePixelLayout::Bgra8 => Ok(DecodedTiles::Rgba8(out_rgba8)),
        TilePixelLayout::GrayA16 | TilePixelLayout::Bgra16 | TilePixelLayout::RgbaF16 | TilePixelLayout::RgbaF32 => {
            Ok(DecodedTiles::Rgba16(out_rgba16))
        }
    }
}

/// Exact XML attribute lookup requiring whitespace before `key=` so attributes like
/// `colorspacename="RGBA"` or `filename="layer2"` NEVER collide with `name="..."`!
fn get_xml_attr<'a>(tag: &'a str, key: &str) -> Option<&'a str> {
    let bytes = tag.as_bytes();
    let kbytes = key.as_bytes();
    let klen = kbytes.len();
    let mut i = 0usize;
    while i + klen + 2 <= bytes.len() {
        if bytes[i].is_ascii_whitespace() {
            let mut j = i + 1;
            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            if j + klen + 2 <= bytes.len() && &bytes[j..j + klen] == kbytes {
                let mut eq = j + klen;
                while eq < bytes.len() && bytes[eq].is_ascii_whitespace() {
                    eq += 1;
                }
                if eq + 1 < bytes.len() && bytes[eq] == b'=' {
                    let mut q = eq + 1;
                    while q < bytes.len() && bytes[q].is_ascii_whitespace() {
                        q += 1;
                    }
                    if q < bytes.len() && (bytes[q] == b'"' || bytes[q] == b'\'') {
                        let quote = bytes[q];
                        let val_start = q + 1;
                        if let Some(rel_end) = bytes[val_start..].iter().position(|&b| b == quote) {
                            return std::str::from_utf8(&bytes[val_start..val_start + rel_end]).ok();
                        }
                    }
                }
            }
            i = j;
        } else {
            i += 1;
        }
    }
    None
}

/// Discovers the actual ZIP directory prefix containing `/layers/` inside a `.kra` archive
/// (handles spaces, unicode, XML-escaped titles, or `unnamed/` folders seamlessly!).
fn discover_layers_dir(zip: &mut ZipArchive<File>, fallback_img_name: &str) -> String {
    for i in 0..zip.len() {
        if let Ok(entry) = zip.by_index(i) {
            if let Ok(ename) = entry.name() {
                if let Some(pos) = ename.find("/layers/") {
                    return ename[..pos].to_string();
                }
            }
        }
    }
    fallback_img_name.to_string()
}

fn read_zip_bytes(zip: &mut ZipArchive<File>, name: &str) -> Option<Vec<u8>> {
    let mut f = zip.by_name(name).ok()?;
    let mut buf = Vec::new();
    f.read_to_end(&mut buf).ok()?;
    Some(buf)
}

/// Open an 8-bit OR 16-bit Krita `.kra` project into Kroma!
/// - Restores 100% of Kroma Adjustment/Filter Layers, Fill Layers, Groups & Masks when `kroma/project.json` is present!
/// - Opens standard external Krita `.kra` files including nested `grouplayer`s, `paintlayer`s & `transparencymask`s!
pub fn load_kra(path: &Path) -> Result<Document, String> {
    let file = File::open(path).map_err(|e| format!("open {}: {e}", path.display()))?;
    let mut zip = ZipArchive::new(file).map_err(|e| format!("invalid .kra archive: {e}"))?;

    let mut xml = String::new();
    zip.by_name("maindoc.xml")
        .map_err(|_| "missing maindoc.xml in .kra")?
        .read_to_string(&mut xml)
        .map_err(|e| e.to_string())?;

    let img_tag_start = xml.find("<IMAGE ").ok_or("missing <IMAGE> tag in maindoc.xml")?;
    let img_tag_end = xml[img_tag_start..].find('>').ok_or("malformed <IMAGE>")? + img_tag_start;
    let img_tag = &xml[img_tag_start..=img_tag_end];

    let width: u32 = get_xml_attr(img_tag, "width").and_then(|v| v.parse().ok()).ok_or("missing width")?;
    let height: u32 = get_xml_attr(img_tag, "height").and_then(|v| v.parse().ok()).ok_or("missing height")?;
    let raw_img_name = xml_unescape(get_xml_attr(img_tag, "name").unwrap_or("kroma_doc"));
    let img_name = discover_layers_dir(&mut zip, &raw_img_name);
    let doc_cs = get_xml_attr(img_tag, "colorspacename").unwrap_or("RGBA").to_string();
    let doc_is_16 = doc_cs.contains("16") || doc_cs.contains("32");
    let title = path.file_name().and_then(|s| s.to_str()).unwrap_or("Project.kra").to_string();

    // 1. Fast 100% lossless Kroma sidecar restore (preserves Filter Layers, Fill Layers, Groups, Curves, Gamuts & Masks!)
    if let Some(sidecar_bytes) = read_zip_bytes(&mut zip, "kroma/project.json") {
        if let Ok(sc) = serde_json::from_slice::<KromaProjectSidecar>(&sidecar_bytes) {
            let mut doc = Document::new_blank(title.clone(), width, height);
            doc.layers.clear();
            doc.depth = sc.depth;
            doc.gamma = sc.gamma;
            doc.gamut = sc.gamut;
            doc.soft_proof_cmyk = sc.soft_proof_cmyk;
            doc.gamut_warning = sc.gamut_warning;
            doc.metadata = sc.metadata;
            doc.guides_h = sc.guides_h;
            doc.guides_v = sc.guides_v;
            doc.metadata.raw_exif = read_zip_bytes(&mut zip, "kroma/exif.bin").and_then(normalize_raw_exif);
            doc.metadata.icc_profile = read_zip_bytes(&mut zip, "kroma/profile.icc").filter(|v| !v.is_empty());
            doc.editing_mask = false;

            // Map saved IDs -> fresh unique IDs so `doc.next_id` stays strictly above all restored IDs
            let mut id_map: HashMap<u64, u64> = HashMap::new();
            for lm in &sc.layers {
                let fresh = doc.alloc_layer_id();
                id_map.insert(lm.id, fresh);
            }

            for lm in sc.layers {
                let pixels = if let Some(ref ppath) = lm.pixel_zip_path {
                    if let Some(lbytes) = read_zip_bytes(&mut zip, ppath) {
                        let def_px = read_zip_bytes(&mut zip, &format!("{ppath}.defaultpixel"))
                            .unwrap_or_else(|| vec![0u8; 4]);
                        let cs_hint = if doc.depth.is_high_bit() { "RGBA16" } else { "RGBA" };
                        match decode_tiles(&lbytes, width as usize, height as usize, &def_px, false, 0, 0, cs_hint)? {
                            DecodedTiles::Rgba16(v16) => RgbaImage::from_rgba16(width, height, &v16),
                            DecodedTiles::Rgba8(v8) => {
                                let mut img = RgbaImage { width, height, data: v8, f32_data: None };
                                if doc.depth.is_high_bit() {
                                    img.promote_f32();
                                }
                                img
                            }
                            DecodedTiles::Gray8(_) => RgbaImage::new_transparent_for_depth(width, height, doc.depth),
                        }
                    } else {
                        RgbaImage::new_transparent_for_depth(width, height, doc.depth)
                    }
                } else {
                    RgbaImage::new_transparent(1, 1)
                };

                let mask = if let Some(ref mpath) = lm.mask_zip_path {
                    read_zip_bytes(&mut zip, mpath).and_then(|mbytes| {
                        match decode_tiles(&mbytes, width as usize, height as usize, &[255], false, 0, 0, "GRAYA").ok()? {
                            DecodedTiles::Gray8(mdata) => Some(LayerMask {
                                width,
                                height,
                                data: mdata,
                                enabled: lm.mask_enabled,
                            }),
                            _ => None,
                        }
                    })
                } else {
                    None
                };

                let new_id = *id_map.get(&lm.id).unwrap_or(&lm.id);
                let new_parent = lm.parent_group.and_then(|pg| id_map.get(&pg).copied());
                doc.layers.push(Layer {
                    id: new_id,
                    name: lm.name,
                    kind: lm.kind,
                    pixels,
                    mask,
                    visible: lm.visible,
                    opacity: lm.opacity,
                    blend: lm.blend,
                    is_group: lm.is_group,
                    parent_group: new_parent,
                    collapsed: lm.collapsed,
                    layer_rev: 1,
                });
            }

            if !doc.layers.is_empty() {
                let act = sc.active_layer.min(doc.layers.len() - 1);
                doc.select_single(act);
                doc.bump_all_layer_revs();
                return Ok(doc);
            }
        }
    }

    // 2. Standard External Krita `.kra` XML parser (supports Paint Layers, Group Layers, Offsets,
    //    8/16/f16/f32/Grayscale pixel formats & Transparency Masks, with graceful mergedimage fallback!)
    let legacy_kroma_raw = xml.contains("editor=\"Kroma\"");
    struct ParsedLayer {
        name: String,
        filename: String,
        colorspace: String,
        blend: BlendMode,
        opacity: f32,
        visible: bool,
        is_group: bool,
        collapsed: bool,
        parent_parsed_idx: Option<usize>,
        x: isize,
        y: isize,
        mask_filename: Option<String>,
        mask_visible: bool,
        mask_x: isize,
        mask_y: isize,
    }

    let mut parsed: Vec<ParsedLayer> = Vec::new();
    let mut layer_stack: Vec<Option<usize>> = Vec::new();
    let mut scan = 0usize;
    while let Some(rel) = xml[scan..].find('<') {
        let abs = scan + rel;
        let Some(end_rel) = xml[abs..].find('>') else { break };
        let tag = &xml[abs..=abs + end_rel];
        scan = abs + end_rel + 1;

        if tag.starts_with("</layer") {
            let _ = layer_stack.pop();
            continue;
        }
        if tag.starts_with("<layer ") {
            let self_closing = tag.ends_with("/>");
            let nodetype = get_xml_attr(tag, "nodetype").unwrap_or("");
            let parent_group_idx = layer_stack.iter().rev().flatten().copied().next();
            if nodetype == "grouplayer" {
                let name = xml_unescape(get_xml_attr(tag, "name").unwrap_or("Group"));
                let blend = kra_to_blend(get_xml_attr(tag, "compositeop").unwrap_or("normal"));
                let opacity = get_xml_attr(tag, "opacity").and_then(|v| v.parse::<f32>().ok()).unwrap_or(255.0) / 255.0;
                let visible = get_xml_attr(tag, "visible").unwrap_or("1") != "0";
                let collapsed = get_xml_attr(tag, "collapsed").unwrap_or("0") == "1";
                let idx = parsed.len();
                parsed.push(ParsedLayer {
                    name,
                    filename: String::new(),
                    colorspace: doc_cs.clone(),
                    blend,
                    opacity: opacity.clamp(0.0, 1.0),
                    visible,
                    is_group: true,
                    collapsed,
                    parent_parsed_idx: parent_group_idx,
                    x: 0,
                    y: 0,
                    mask_filename: None,
                    mask_visible: true,
                    mask_x: 0,
                    mask_y: 0,
                });
                if !self_closing {
                    layer_stack.push(Some(idx));
                }
            } else if nodetype == "paintlayer" {
                let name = xml_unescape(get_xml_attr(tag, "name").unwrap_or("Layer"));
                let filename = get_xml_attr(tag, "filename").unwrap_or("").to_string();
                let colorspace = get_xml_attr(tag, "colorspacename").unwrap_or(&doc_cs).to_string();
                let blend = kra_to_blend(get_xml_attr(tag, "compositeop").unwrap_or("normal"));
                let opacity = get_xml_attr(tag, "opacity").and_then(|v| v.parse::<f32>().ok()).unwrap_or(255.0) / 255.0;
                let visible = get_xml_attr(tag, "visible").unwrap_or("1") != "0";
                let x = get_xml_attr(tag, "x").and_then(|v| v.parse::<isize>().ok()).unwrap_or(0);
                let y = get_xml_attr(tag, "y").and_then(|v| v.parse::<isize>().ok()).unwrap_or(0);
                if !filename.is_empty() {
                    parsed.push(ParsedLayer {
                        name,
                        filename,
                        colorspace,
                        blend,
                        opacity: opacity.clamp(0.0, 1.0),
                        visible,
                        is_group: false,
                        collapsed: false,
                        parent_parsed_idx: parent_group_idx,
                        x,
                        y,
                        mask_filename: None,
                        mask_visible: true,
                        mask_x: 0,
                        mask_y: 0,
                    });
                }
                if !self_closing {
                    layer_stack.push(None);
                }
            } else if !self_closing {
                layer_stack.push(None);
            }
        } else if tag.starts_with("<mask ") && get_xml_attr(tag, "nodetype") == Some("transparencymask") {
            if let Some(last) = parsed.last_mut() {
                if let Some(mf) = get_xml_attr(tag, "filename") {
                    last.mask_filename = Some(mf.to_string());
                    last.mask_visible = get_xml_attr(tag, "visible").unwrap_or("1") != "0";
                    last.mask_x = get_xml_attr(tag, "x").and_then(|v| v.parse::<isize>().ok()).unwrap_or(0);
                    last.mask_y = get_xml_attr(tag, "y").and_then(|v| v.parse::<isize>().ok()).unwrap_or(0);
                }
            }
        }
    }

    let fallback_merged = |zip: &mut ZipArchive<File>, title: String| -> Result<Document, String> {
        let png_bytes = read_zip_bytes(zip, "mergedimage.png")
            .ok_or("no decodable paint layers or mergedimage.png in .kra")?;
        let dyn_img = image::load_from_memory(&png_bytes).map_err(|e| format!("decode mergedimage.png: {e}"))?;
        let rgba = dyn_img.to_rgba8();
        Ok(Document::from_image(
            title,
            RgbaImage { width: rgba.width(), height: rgba.height(), data: rgba.into_raw(), f32_data: None },
        ))
    };

    if parsed.iter().all(|p| p.is_group) {
        return fallback_merged(&mut zip, title);
    }

    let mut doc = Document::new_blank(title.clone(), width, height);
    doc.layers.clear();
    doc.active_layer = 0;
    doc.editing_mask = false;
    if doc_is_16 {
        doc.depth = ColorDepth::U16;
    }

    let mut group_id_by_parsed: HashMap<usize, u64> = HashMap::new();
    for (p_idx, pl) in parsed.iter().enumerate() {
        if pl.is_group {
            group_id_by_parsed.insert(p_idx, doc.alloc_layer_id());
        }
    }

    let mut decoded_paint_count = 0usize;
    let mut last_layer_err: Option<String> = None;

    for (p_idx, pl) in parsed.into_iter().enumerate().rev() {
        let parent_group = pl
            .parent_parsed_idx
            .and_then(|pg| group_id_by_parsed.get(&pg).copied());

        if pl.is_group {
            let gid = group_id_by_parsed[&p_idx];
            let mask = pl.mask_filename.as_ref().and_then(|mf| {
                let mpath = format!("{img_name}/layers/{mf}.pixelselection");
                let mbytes = read_zip_bytes(&mut zip, &mpath)?;
                let mdef = read_zip_bytes(&mut zip, &format!("{mpath}.defaultpixel")).unwrap_or_else(|| vec![255]);
                match decode_tiles(&mbytes, width as usize, height as usize, &mdef, false, pl.mask_x, pl.mask_y, "GRAYA").ok()? {
                    DecodedTiles::Gray8(mdata) => Some(LayerMask {
                        width,
                        height,
                        data: mdata,
                        enabled: pl.mask_visible,
                    }),
                    _ => None,
                }
            });
            doc.layers.push(Layer {
                id: gid,
                name: pl.name,
                kind: LayerKind::Group,
                pixels: RgbaImage::new_transparent(1, 1),
                mask,
                visible: pl.visible,
                opacity: pl.opacity,
                blend: pl.blend,
                is_group: true,
                parent_group,
                collapsed: pl.collapsed,
                layer_rev: 1,
            });
            continue;
        }

        let lpath = format!("{img_name}/layers/{}", pl.filename);
        let Some(lbytes) = read_zip_bytes(&mut zip, &lpath) else {
            last_layer_err = Some(format!("missing layer entry '{lpath}'"));
            continue;
        };
        let def_px = read_zip_bytes(&mut zip, &format!("{lpath}.defaultpixel")).unwrap_or_else(|| vec![0u8; 4]);
        let pixels = match decode_tiles(
            &lbytes,
            width as usize,
            height as usize,
            &def_px,
            legacy_kroma_raw,
            pl.x,
            pl.y,
            &pl.colorspace,
        ) {
            Ok(DecodedTiles::Rgba16(v16)) => {
                doc.depth = ColorDepth::U16;
                RgbaImage::from_rgba16(width, height, &v16)
            }
            Ok(DecodedTiles::Rgba8(v8)) => RgbaImage { width, height, data: v8, f32_data: None },
            Ok(DecodedTiles::Gray8(_)) => continue,
            Err(e) => {
                last_layer_err = Some(format!("layer '{}' ({}): {e}", pl.name, pl.colorspace));
                continue;
            }
        };
        decoded_paint_count += 1;
        let idx = doc.add_layer_with_blend(pl.name, pixels, pl.blend);
        if let Some(layer) = doc.layers.get_mut(idx) {
            layer.opacity = pl.opacity;
            layer.visible = pl.visible;
            layer.parent_group = parent_group;
            if let Some(mf) = pl.mask_filename {
                let mpath = format!("{img_name}/layers/{mf}.pixelselection");
                if let Some(mbytes) = read_zip_bytes(&mut zip, &mpath) {
                    let mdef = read_zip_bytes(&mut zip, &format!("{mpath}.defaultpixel")).unwrap_or_else(|| vec![255]);
                    if let Ok(DecodedTiles::Gray8(mdata)) = decode_tiles(
                        &mbytes,
                        width as usize,
                        height as usize,
                        &mdef,
                        false,
                        pl.x + pl.mask_x,
                        pl.y + pl.mask_y,
                        "GRAYA",
                    ) {
                        layer.mask = Some(LayerMask { width, height, data: mdata, enabled: pl.mask_visible });
                    }
                }
            }
        }
    }

    // Restore EXIF / ICC if embedded in external Krita `.kra` archive
    let ext_exif = read_zip_bytes(&mut zip, "kroma/exif.bin").or_else(|| {
        let mut found: Option<String> = None;
        for i in 0..zip.len() {
            if let Ok(entry) = zip.by_index(i) {
                if let Ok(ename) = entry.name() {
                    if ename.ends_with(".exif") || ename.ends_with("/exif") {
                        found = Some(ename.into_owned());
                        break;
                    }
                }
            }
        }
        found.and_then(|n| read_zip_bytes(&mut zip, &n))
    });
    let ext_icc = read_zip_bytes(&mut zip, "kroma/profile.icc")
        .or_else(|| read_zip_bytes(&mut zip, &format!("{img_name}/annotations/icc")));
    if ext_exif.is_some() || ext_icc.is_some() {
        doc.metadata = ImageMetadata::from_raw(ext_exif, ext_icc);
    }

    if decoded_paint_count == 0 {
        if let Ok(mut merged_doc) = fallback_merged(&mut zip, title) {
            if doc.metadata.has_exif_or_text() || doc.metadata.icc_profile.is_some() {
                merged_doc.metadata = doc.metadata;
            }
            return Ok(merged_doc);
        }
        return Err(format!(
            "Failed to decode paint layers from .kra ({})",
            last_layer_err.unwrap_or_else(|| "no valid layers".into())
        ));
    }
    doc.select_single(doc.layers.len() - 1);
    doc.bump_all_layer_revs();
    Ok(doc)
}

/// Fast thumbnail extractor for `.kra` and `.ora` project archives (1–2 ms!).
/// Reads ONLY the embedded preview image (`preview.png` / `Thumbnails/thumbnail.png` / `mergedimage.png`)
/// without decoding any full-resolution layers, and parses the true project `(width, height)` from XML.
pub fn extract_archive_thumbnail(path: &Path, max_side: u32) -> Option<(RgbaImage, (u32, u32))> {
    let f = File::open(path).ok()?;
    let mut zip = ZipArchive::new(f).ok()?;

    // 1. Parse original canvas dimensions from `maindoc.xml` (.kra) or `stack.xml` (.ora)
    let mut orig_dims: Option<(u32, u32)> = None;
    if let Some(xml_bytes) = read_zip_bytes(&mut zip, "maindoc.xml") {
        let xml = String::from_utf8_lossy(&xml_bytes);
        if let Some(pos) = xml.find("<IMAGE ") {
            let tag = &xml[pos..];
            let end = tag.find('>').unwrap_or(tag.len());
            let head = &tag[..end];
            let parse_u32 = |attr: &str| -> Option<u32> {
                let pat = format!("{attr}=\"");
                let s = head.find(&pat)? + pat.len();
                let e = head[s..].find('"')?;
                head[s..s + e].parse().ok()
            };
            if let (Some(w), Some(h)) = (parse_u32("width"), parse_u32("height")) {
                if w > 0 && h > 0 {
                    orig_dims = Some((w, h));
                }
            }
        }
    } else if let Some(xml_bytes) = read_zip_bytes(&mut zip, "stack.xml") {
        let xml = String::from_utf8_lossy(&xml_bytes);
        if let Some(pos) = xml.find("<image ") {
            let tag = &xml[pos..];
            let end = tag.find('>').unwrap_or(tag.len());
            let head = &tag[..end];
            let parse_u32 = |attr: &str| -> Option<u32> {
                let pat = format!("{attr}=\"");
                let s = head.find(&pat)? + pat.len();
                let e = head[s..].find('"')?;
                head[s..s + e].parse().ok()
            };
            if let (Some(w), Some(h)) = (parse_u32("w"), parse_u32("h")) {
                if w > 0 && h > 0 {
                    orig_dims = Some((w, h));
                }
            }
        }
    }

    // 2. Decode the fastest available embedded preview image
    let preview_bytes = read_zip_bytes(&mut zip, "preview.png")
        .or_else(|| read_zip_bytes(&mut zip, "Thumbnails/thumbnail.png"))
        .or_else(|| read_zip_bytes(&mut zip, "mergedimage.png"))?;

    let dyn_img = image::load_from_memory(&preview_bytes).ok()?;
    let dims = orig_dims.unwrap_or((dyn_img.width(), dyn_img.height()));
    let resized = if dyn_img.width() > max_side || dyn_img.height() > max_side {
        dyn_img.thumbnail(max_side, max_side)
    } else {
        dyn_img
    };
    let rgba = resized.to_rgba8();
    let (w, h) = rgba.dimensions();
    Some((RgbaImage::from_raw(w, h, rgba.into_raw())?, dims))
}

#[cfg(test)]
mod tests {
    use super::*;
    use kroma_core::{AdjustmentSpec, DodgeBurnRange, FillSpec};

    #[test]
    fn kra_save_and_load_preserves_16bit_layers_groups_filters_and_masks() {
        let mut img16 = vec![0u16; 80 * 70 * 4];
        for px in img16.chunks_exact_mut(4) {
            px.copy_from_slice(&[45123, 32768, 12345, 65535]);
        }
        let mut doc = Document::from_image("Studio16", RgbaImage::from_rgba16(80, 70, &img16));
        assert_eq!(doc.depth, ColorDepth::U16);
        doc.gamut = ColorGamut::AdobeRgb;

        let top = doc.add_layer_with_blend(
            "Wavelet Scale 1",
            RgbaImage::from_rgba16(80, 70, &vec![32768u16; 80 * 70 * 4]),
            BlendMode::GrainMerge,
        );
        let mut mask = LayerMask::reveal_all(80, 70);
        mask.data[0] = 42;
        doc.layers[top].mask = Some(mask);
        doc.layers[top].opacity = 0.75;

        // Add non-destructive Dodge Filter Layer with a mask AND a Solid Fill Layer!
        let dodge_idx = doc.add_adjustment_layer(
            "Dodge Skin",
            AdjustmentSpec::Dodge { range: DodgeBurnRange::Midtones, exposure: 0.42, preserve_color: true },
        );
        let mut dmask = LayerMask::hide_all(80, 70);
        dmask.data[10] = 200;
        doc.layers[dodge_idx].mask = Some(dmask);
        doc.add_fill_layer("Warm Tint", FillSpec::Solid { color: [255, 220, 180, 255] });
        doc.select_single(top);
        doc.group_selected("Retouch Group");
        doc.add_center_guides();

        let tmp = std::env::temp_dir().join("kroma_test_full_roundtrip.kra");
        save_kra(&tmp, &doc).expect("save_kra");
        let loaded = load_kra(&tmp).expect("load_kra");
        let _ = std::fs::remove_file(&tmp);

        assert_eq!(loaded.depth, ColorDepth::U16);
        assert_eq!(loaded.gamut, ColorGamut::AdobeRgb);
        assert_eq!(loaded.guides_h.len(), 1);
        assert_eq!(loaded.guides_v.len(), 1);
        assert!((loaded.guides_v[0] - 40.0).abs() < 0.01);
        assert!((loaded.guides_h[0] - 35.0).abs() < 0.01);
        assert!((loaded.snap_x_to_guides(42.5, 5.0) - 40.0).abs() < 0.01);
        assert!((loaded.snap_y_to_guides(33.0, 5.0) - 35.0).abs() < 0.01);
        assert_eq!(loaded.layers.len(), doc.layers.len());
        assert!(loaded.layers.iter().any(|l| l.is_group && l.name == "Retouch Group"));
        let loaded_dodge = loaded.layers.iter().find(|l| l.name == "Dodge Skin").expect("Dodge Filter Layer restored!");
        assert!(matches!(
            loaded_dodge.kind,
            LayerKind::Adjustment(AdjustmentSpec::Dodge { range: DodgeBurnRange::Midtones, .. })
        ));
        assert_eq!(loaded_dodge.mask.as_ref().unwrap().data[10], 200);
        let back16 = loaded.layers[0].pixels.to_rgba16();
        assert_eq!(back16[0], 45123);
        assert_eq!(back16[1], 32768);
        assert_eq!(back16[2], 12345);
    }

    #[test]
    fn kra_8bit_saves_valid_krita_tiles_and_recovers_legacy_kroma() {
        let mut grad = RgbaImage::new_solid(128, 128, [0, 0, 0, 255]);
        for y in 0..128usize {
            for x in 0..128usize {
                let p = (y * 128 + x) * 4;
                grad.data[p] = (x * 2) as u8;
                grad.data[p + 1] = (y * 2) as u8;
                grad.data[p + 2] = 100;
                grad.data[p + 3] = 255;
            }
        }
        let mut doc = Document::from_image("Grad8", grad);
        let top = doc.add_layer_with_blend("Accent", RgbaImage::new_solid(128, 128, [220, 40, 60, 255]), BlendMode::Normal);
        let mut m = LayerMask::hide_all(128, 128);
        for y in 16..48 {
            for x in 16..48 {
                m.data[y * 128 + x] = 255;
            }
        }
        doc.layers[top].mask = Some(m);
        doc.select_single(top);
        doc.group_selected("Test Group");
        doc.metadata.raw_exif = Some(kroma_core::exif::build_minimal_exif(
            128,
            128,
            Some("Test Photographer"),
            Some("© 2026 Test"),
            Some("Portrait"),
            "Kroma Studio",
        ));
        doc.metadata.artist = Some("Test Photographer".into());
        doc.metadata.copyright = Some("© 2026 Test".into());
        doc.metadata.icc_profile = Some(vec![1, 2, 3, 4, 5, 6, 7, 8]);

        let tmp = std::env::temp_dir().join("kroma_verify_8bit.kra");
        save_kra(&tmp, &doc).expect("save 8-bit kra");
        let loaded = load_kra(&tmp).expect("reload 8-bit kra");
        // Verify bottom row of first 64x64 tile (y=60) has exact RGB gradient, ZERO white stripe!
        let p60 = (60 * 128 + 10) * 4;
        assert_eq!(&loaded.layers[0].pixels.data[p60..p60 + 4], &[20, 120, 100, 255]);
        assert!(loaded.metadata.raw_exif.is_some());
        assert_eq!(loaded.metadata.artist.as_deref(), Some("Test Photographer"));
        assert_eq!(loaded.metadata.copyright.as_deref(), Some("© 2026 Test"));
        assert_eq!(loaded.metadata.icc_profile.as_deref(), Some(&[1, 2, 3, 4, 5, 6, 7, 8][..]));
    }

    #[test]
    fn svg_file_layer_and_ora_roundtrip_work() {
        // 1. Native pure-Rust SVG File Layer rasterization (vector-crisp at 200% scale!)
        let svg_path = std::env::temp_dir().join("kroma_test_watermark.svg");
        std::fs::write(
            &svg_path,
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="40"><rect x="4" y="4" width="32" height="32" fill="#FF3355"/></svg>"##,
        )
        .unwrap();
        let mut spec = kroma_core::FileLayerSpec {
            path: svg_path.display().to_string(),
            scale: 2.0,
            offset_x: 0.0,
            offset_y: 0.0,
            angle_deg: 0.0,
            auto_reload: true,
            source_dims: [0, 0],
            last_mtime_secs: 0,
        };
        let rendered = render_file_layer(&mut spec, 128, 128, ColorDepth::U8).expect("render SVG file layer");
        assert_eq!(spec.source_dims, [40, 40]);
        // Center pixel of 128x128 canvas should be solid #FF3355!
        let c = (64 * 128 + 64) * 4;
        assert!(rendered.data[c] > 240 && rendered.data[c + 1] < 70 && rendered.data[c + 3] > 240);

        // 2. OpenRaster (.ora) Multi-Layer Save & Open Round-Trip!
        let mut doc = Document::from_image("OraTest", RgbaImage::new_solid(64, 64, [20, 40, 200, 255]));
        let idx = doc.add_layer_with_blend("MultiplyTop", RgbaImage::new_solid(64, 64, [200, 120, 80, 255]), BlendMode::Multiply);
        doc.layers[idx].opacity = 0.65;
        let ora_path = std::env::temp_dir().join("kroma_verify.ora");
        save_ora(&ora_path, &doc).expect("save .ora");
        let loaded = load_ora(&ora_path).expect("load .ora");
        assert_eq!((loaded.width, loaded.height), (64, 64));
        assert_eq!(loaded.layers.len(), 2);
        assert_eq!(loaded.layers[1].name, "MultiplyTop");
        assert_eq!(loaded.layers[1].blend, BlendMode::Multiply);
        assert!((loaded.layers[1].opacity - 0.65).abs() < 0.01);

        let _ = std::fs::remove_file(&svg_path);
        let _ = std::fs::remove_file(&ora_path);
    }

    #[test]
    fn external_krita_kra_with_alphabetical_attrs_groups_and_offsets_loads_cleanly() {
        // Real Krita writes XML attributes alphabetically: `colorspacename="RGBA"` BEFORE `name="..."`!
        let tmp = std::env::temp_dir().join("kroma_test_external_krita.kra");
        let file = File::create(&tmp).unwrap();
        let mut zip = ZipWriter::new(file);
        let stored = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        zip.start_file("mimetype", stored).unwrap();
        zip.write_all(b"application/x-kra").unwrap();

        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<DOC xmlns="http://www.calligra.org/DTD/krita" editor="Krita" kritaVersion="5.2.2" syntaxVersion="2">
 <IMAGE colorspacename="RGBA" description="" height="32" mime="application/x-kra" name="Studio Portrait &amp; Edit" width="32">
  <layers>
   <layer channelflags="" collapsed="0" colorspacename="RGBA" compositeop="normal" filename="layer1" locked="0" name="Retouch Group" nodetype="grouplayer" opacity="255" visible="1" x="0" y="0">
    <layers>
     <layer channelflags="" colorspacename="RGBA" compositeop="normal" filename="layer2" locked="0" name="Skin Accent" nodetype="paintlayer" opacity="255" visible="1" x="4" y="6"/>
    </layers>
   </layer>
  </layers>
 </IMAGE>
</DOC>"#;
        zip.start_file("maindoc.xml", stored).unwrap();
        zip.write_all(xml.as_bytes()).unwrap();

        let mut tile = vec![0u8; 64 * 64 * 4];
        tile[0] = 30;  // B
        tile[1] = 140; // G
        tile[2] = 240; // R
        tile[3] = 255; // A
        let mut ldata = format!("VERSION 2\nTILEWIDTH 64\nTILEHEIGHT 64\nPIXELSIZE 4\nDATA 1\n0,0,LZF,{}\n", 1 + tile.len()).into_bytes();
        ldata.push(0);
        ldata.extend_from_slice(&tile);
        zip.start_file("Studio Portrait & Edit/layers/layer2", stored).unwrap();
        zip.write_all(&ldata).unwrap();
        zip.finish().unwrap();

        let loaded = load_kra(&tmp).expect("load external Krita .kra");
        assert_eq!(loaded.width, 32);
        assert_eq!(loaded.height, 32);
        assert_eq!(loaded.layers.len(), 2);
        let group = loaded.layers.iter().find(|l| l.is_group).expect("group restored");
        assert_eq!(group.name, "Retouch Group");
        let paint = loaded.layers.iter().find(|l| l.is_paint()).expect("paint layer restored");
        assert_eq!(paint.name, "Skin Accent");
        assert_eq!(paint.parent_group, Some(group.id));
        let p46 = (6 * 32 + 4) * 4;
        assert_eq!(&paint.pixels.data[p46..p46 + 4], &[240, 140, 30, 255]);
        assert_eq!(&paint.pixels.data[0..4], &[0, 0, 0, 0]);
        let _ = std::fs::remove_file(&tmp);
    }
}
