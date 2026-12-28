//! Native OpenRaster (`.ora`) Multi-Layer Interchange Module!
//!
//! Opens & saves standard OpenRaster (`.ora`) archives cleanly for seamless multi-layer interchange
//! with **GIMP, Krita, MyPaint, Pinta**, and other Linux/cross-platform studio tools (zero extra crates!).

use std::fs::File;
use std::io::{Cursor, Read, Write};
use std::path::Path;

use kroma_core::{BlendMode, Document, RgbaImage};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

fn blend_to_ora(b: BlendMode) -> &'static str {
    match b {
        BlendMode::Normal => "svg:src-over",
        BlendMode::Multiply => "svg:multiply",
        BlendMode::Screen => "svg:screen",
        BlendMode::Overlay => "svg:overlay",
        BlendMode::Darken => "svg:darken",
        BlendMode::Lighten => "svg:lighten",
        BlendMode::ColorDodge => "svg:color-dodge",
        BlendMode::Burn => "svg:color-burn",
        BlendMode::HardLight => "svg:hard-light",
        BlendMode::SoftLight => "svg:soft-light",
        BlendMode::Difference => "svg:difference",
        BlendMode::Hue => "svg:hue",
        BlendMode::Saturation => "svg:saturation",
        BlendMode::Color => "svg:color",
        BlendMode::Luminosity => "svg:luminosity",
        BlendMode::Addition => "svg:plus",
        BlendMode::Erase => "svg:dst-out",
        _ => "svg:src-over",
    }
}

fn ora_to_blend(s: &str) -> BlendMode {
    match s {
        "svg:multiply" => BlendMode::Multiply,
        "svg:screen" => BlendMode::Screen,
        "svg:overlay" => BlendMode::Overlay,
        "svg:darken" => BlendMode::Darken,
        "svg:lighten" => BlendMode::Lighten,
        "svg:color-dodge" => BlendMode::ColorDodge,
        "svg:color-burn" => BlendMode::Burn,
        "svg:hard-light" => BlendMode::HardLight,
        "svg:soft-light" => BlendMode::SoftLight,
        "svg:difference" => BlendMode::Difference,
        "svg:hue" => BlendMode::Hue,
        "svg:saturation" => BlendMode::Saturation,
        "svg:color" => BlendMode::Color,
        "svg:luminosity" => BlendMode::Luminosity,
        "svg:plus" | "krita:add" => BlendMode::Addition,
        "svg:dst-out" => BlendMode::Erase,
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

fn get_attr<'a>(tag: &'a str, key: &str) -> Option<&'a str> {
    let needle = format!("{key}=\"");
    let start = tag.find(&needle)? + needle.len();
    let end = tag[start..].find('"')? + start;
    Some(&tag[start..end])
}

fn encode_png_rgba(img: &RgbaImage) -> Result<Vec<u8>, String> {
    use image::ImageEncoder;
    let mut buf = Cursor::new(Vec::new());
    let enc = image::codecs::png::PngEncoder::new_with_quality(
        &mut buf,
        image::codecs::png::CompressionType::Fast,
        image::codecs::png::FilterType::Adaptive,
    );
    enc.write_image(&img.data, img.width, img.height, image::ExtendedColorType::Rgba8)
        .map_err(|e| format!("PNG encode: {e}"))?;
    Ok(buf.into_inner())
}

/// Save a Kroma `Document` as a 100% spec-compliant OpenRaster (`.ora`) multi-layer archive!
pub fn save_ora(path: &Path, doc: &Document) -> Result<(), String> {
    let file = File::create(path).map_err(|e| format!("Create {}: {e}", path.display()))?;
    let mut zip = ZipWriter::new(std::io::BufWriter::with_capacity(256 * 1024, file));
    let stored = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    let deflated = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Deflated)
        .compression_level(Some(1));

    // OpenRaster spec requires uncompressed `mimetype` as the very first entry!
    zip.start_file("mimetype", stored).map_err(|e| e.to_string())?;
    zip.write_all(b"image/openraster").map_err(|e| e.to_string())?;

    let mut stack_xml = format!(
        "<?xml version='1.0' encoding='UTF-8'?>\n<image version=\"0.0.3\" w=\"{}\" h=\"{}\">\n  <stack>\n",
        doc.width, doc.height
    );

    // OpenRaster stack lists top-most layers first (`rev()`).
    let mut png_layers: Vec<(String, Vec<u8>)> = Vec::new();
    let mut layer_num = 0usize;
    for layer in doc.layers.iter().rev() {
        if !layer.has_raster_pixels() {
            continue;
        }
        layer_num += 1;
        let src_path = format!("data/layer{layer_num}.png");
        let vis = if layer.visible { "visible" } else { "hidden" };
        let op = layer.opacity.clamp(0.0, 1.0);
        let comp_op = blend_to_ora(layer.blend);

        // Bake active Transparency Mask cleanly into layer alpha for full GIMP/Krita/MyPaint fidelity!
        let mut baked = layer.pixels.clone();
        if let Some(ref m) = layer.mask {
            if m.enabled && m.width == baked.width && m.height == baked.height {
                for (px, &mv) in baked.data.chunks_exact_mut(4).zip(m.data.iter()) {
                    px[3] = ((px[3] as u32 * mv as u32 + 127) / 255) as u8;
                }
            }
        }
        png_layers.push((src_path.clone(), encode_png_rgba(&baked)?));
        stack_xml.push_str(&format!(
            "    <layer name=\"{}\" src=\"{}\" x=\"0\" y=\"0\" opacity=\"{:.4}\" visibility=\"{}\" composite-op=\"{}\" />\n",
            xml_escape(&layer.name),
            src_path,
            op,
            vis,
            comp_op
        ));
    }

    // If document only had Filter/Fill layers, export merged composite as a single layer
    if png_layers.is_empty() {
        let merged = doc.composite();
        png_layers.push(("data/layer1.png".into(), encode_png_rgba(&merged)?));
        stack_xml.push_str(
            "    <layer name=\"Composite\" src=\"data/layer1.png\" x=\"0\" y=\"0\" opacity=\"1.0\" visibility=\"visible\" composite-op=\"svg:src-over\" />\n",
        );
    }

    stack_xml.push_str("  </stack>\n</image>\n");
    zip.start_file("stack.xml", deflated).map_err(|e| e.to_string())?;
    zip.write_all(stack_xml.as_bytes()).map_err(|e| e.to_string())?;

    for (p, bytes) in png_layers {
        zip.start_file(&p, stored).map_err(|e| e.to_string())?;
        zip.write_all(&bytes).map_err(|e| e.to_string())?;
    }

    // Write `mergedimage.png` + `Thumbnails/thumbnail.png` per OpenRaster spec
    let merged = doc.composite();
    let merged_png = encode_png_rgba(&merged)?;
    zip.start_file("mergedimage.png", stored).map_err(|e| e.to_string())?;
    zip.write_all(&merged_png).map_err(|e| e.to_string())?;

    let scale = (256.0 / merged.width.max(merged.height).max(1) as f32).min(1.0);
    let tw = ((merged.width as f32 * scale).round() as u32).max(16);
    let th = ((merged.height as f32 * scale).round() as u32).max(16);
    let thumb_png = encode_png_rgba(&merged.resize_bilinear(tw, th))?;
    zip.start_file("Thumbnails/thumbnail.png", stored).map_err(|e| e.to_string())?;
    zip.write_all(&thumb_png).map_err(|e| e.to_string())?;

    zip.finish().map_err(|e| e.to_string())?;
    Ok(())
}

/// Load a multi-layer OpenRaster (`.ora`) file from GIMP, Krita, MyPaint, or Pinta into a Kroma `Document`!
pub fn load_ora(path: &Path) -> Result<Document, String> {
    let file = File::open(path).map_err(|e| format!("Open {}: {e}", path.display()))?;
    let mut zip = ZipArchive::new(file).map_err(|e| format!("Invalid .ora archive: {e}"))?;

    let mut stack_xml = String::new();
    zip.by_name("stack.xml")
        .map_err(|_| "Missing stack.xml inside .ora archive".to_string())?
        .read_to_string(&mut stack_xml)
        .map_err(|e| e.to_string())?;

    let title = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("Untitled.ora")
        .to_string();

    let mut doc_w = 0u32;
    let mut doc_h = 0u32;
    struct ParsedOraLayer {
        name: String,
        src: String,
        x: i32,
        y: i32,
        opacity: f32,
        visible: bool,
        blend: BlendMode,
    }
    let mut parsed: Vec<ParsedOraLayer> = Vec::new();

    let mut scan = 0usize;
    while let Some(rel) = stack_xml[scan..].find('<') {
        let abs = scan + rel;
        let Some(end_rel) = stack_xml[abs..].find('>') else { break };
        let tag = &stack_xml[abs..=abs + end_rel];
        scan = abs + end_rel + 1;

        if tag.starts_with("<image ") {
            doc_w = get_attr(tag, "w").and_then(|v| v.parse().ok()).unwrap_or(doc_w);
            doc_h = get_attr(tag, "h").and_then(|v| v.parse().ok()).unwrap_or(doc_h);
        } else if tag.starts_with("<layer ") {
            if let Some(src) = get_attr(tag, "src") {
                let name = xml_unescape(get_attr(tag, "name").unwrap_or("Layer"));
                let x = get_attr(tag, "x").and_then(|v| v.parse().ok()).unwrap_or(0);
                let y = get_attr(tag, "y").and_then(|v| v.parse().ok()).unwrap_or(0);
                let opacity = get_attr(tag, "opacity").and_then(|v| v.parse().ok()).unwrap_or(1.0);
                let visible = get_attr(tag, "visibility").unwrap_or("visible") != "hidden";
                let blend = ora_to_blend(get_attr(tag, "composite-op").unwrap_or("svg:src-over"));
                parsed.push(ParsedOraLayer {
                    name,
                    src: src.to_string(),
                    x,
                    y,
                    opacity,
                    visible,
                    blend,
                });
            }
        }
    }

    if doc_w == 0 || doc_h == 0 {
        return Err("Invalid .ora canvas dimensions in stack.xml".into());
    }

    let mut doc = Document::new_blank(title, doc_w, doc_h);
    doc.layers.clear();

    // OpenRaster lists top-most layer first -> iterate in reverse for bottom-to-top Kroma stack!
    for pl in parsed.into_iter().rev() {
        let mut png_bytes = Vec::new();
        let Ok(mut entry) = zip.by_name(&pl.src) else { continue };
        if entry.read_to_end(&mut png_bytes).is_err() {
            continue;
        }
        let Ok(dyn_img) = image::load_from_memory(&png_bytes) else { continue };
        let rgba = dyn_img.to_rgba8();
        let (lw, lh) = rgba.dimensions();
        let lraw = rgba.into_raw();

        let pixels = if lw == doc_w && lh == doc_h && pl.x == 0 && pl.y == 0 {
            RgbaImage { width: doc_w, height: doc_h, data: lraw, f32_data: None }
        } else {
            let mut canvas = RgbaImage::new_transparent(doc_w, doc_h);
            for sy in 0..(lh as usize) {
                let dy = pl.y + sy as i32;
                if dy < 0 || dy >= doc_h as i32 {
                    continue;
                }
                for sx in 0..(lw as usize) {
                    let dx = pl.x + sx as i32;
                    if dx < 0 || dx >= doc_w as i32 {
                        continue;
                    }
                    let si = (sy * lw as usize + sx) * 4;
                    let di = (dy as usize * doc_w as usize + dx as usize) * 4;
                    canvas.data[di..di + 4].copy_from_slice(&lraw[si..si + 4]);
                }
            }
            canvas
        };

        let idx = doc.add_layer_with_blend(pl.name, pixels, pl.blend);
        if let Some(l) = doc.layers.get_mut(idx) {
            l.opacity = pl.opacity.clamp(0.0, 1.0);
            l.visible = pl.visible;
        }
    }

    if doc.layers.is_empty() {
        return Err("No readable layers found in .ora archive".into());
    }
    doc.select_single(doc.layers.len() - 1);
    doc.bump_all_layer_revs();
    Ok(doc)
}
