//! Linked File Layer Loader & Renderer (Zero-Bloat External App Interchange!)
//!
//! Supports linking external files directly as live non-destructive layers:
//! - **SVG Vector Graphics (`.svg`)** (Inkscape, TraceDraw, Illustrator): rendered natively in pure
//!   Rust via `resvg` at exact scaled output resolution (razor-sharp logos & watermarks at any scale!)
//! - **Krita (`.kra`) & OpenRaster (`.ora`)** (GIMP, Krita, MyPaint, Pinta): instant read of embedded `mergedimage.png`
//! - **Photos & Graphics (`.png`, `.jpg`, `.jpeg`, `.tif`, `.tiff`, `.webp`)**: native decode + EXIF auto-orient
//! - **GIMP (`.xcf`) & Photoshop (`.psd`)**: automatic lossless flatten via `magick` CLI if installed!

use std::fs::{self, File};
use std::io::Read;
use std::path::Path;
use std::process::Command;
use std::time::UNIX_EPOCH;

use kroma_core::{ColorDepth, FileLayerSpec, ResizeFilter, RgbaImage};
use zip::ZipArchive;

/// Returns the file's modified timestamp in Unix seconds (0 if unavailable).
pub fn file_mtime_secs(path: &Path) -> u64 {
    fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Opens the linked file in the user's OS default application (Inkscape, Krita, GIMP, etc.)!
pub fn open_file_externally(path: &Path) -> Result<(), String> {
    if !path.exists() {
        return Err(format!("Linked file not found: {}", path.display()));
    }
    #[cfg(target_os = "linux")]
    let res = Command::new("xdg-open").arg(path).spawn();
    #[cfg(target_os = "macos")]
    let res = Command::new("open").arg(path).spawn();
    #[cfg(target_os = "windows")]
    let res = Command::new("cmd").args(["/C", "start", ""]).arg(path).spawn();

    res.map(|_| ()).map_err(|e| format!("Failed launching external editor: {e}"))
}

fn load_svg_rgba(path: &Path, scale: f32) -> Result<(RgbaImage, [u32; 2]), String> {
    let svg_bytes = fs::read(path).map_err(|e| format!("Read SVG failed: {e}"))?;
    let mut opt = resvg::usvg::Options::default();
    if let Some(parent) = path.parent() {
        opt.resources_dir = Some(parent.to_path_buf());
    }
    // Load system fonts so SVG text watermarks/logos render accurately!
    opt.fontdb_mut().load_system_fonts();
    let tree = resvg::usvg::Tree::from_data(&svg_bytes, &opt)
        .map_err(|e| format!("Parse SVG failed: {e}"))?;

    let sz = tree.size();
    let nat_w = sz.width().ceil().max(1.0) as u32;
    let nat_h = sz.height().ceil().max(1.0) as u32;
    let eff_scale = scale.clamp(0.02, 8.0);
    let out_w = ((sz.width() * eff_scale).round() as u32).clamp(2, 8192);
    let out_h = ((sz.height() * eff_scale).round() as u32).clamp(2, 8192);
    let sx = out_w as f32 / sz.width().max(1.0);
    let sy = out_h as f32 / sz.height().max(1.0);

    let mut pixmap = resvg::tiny_skia::Pixmap::new(out_w, out_h)
        .ok_or_else(|| "Could not allocate SVG pixmap".to_string())?;
    let ts = resvg::tiny_skia::Transform::from_scale(sx, sy);
    resvg::render(&tree, ts, &mut pixmap.as_mut());

    // Un-premultiply tiny_skia premultiplied RGBA -> Kroma straight-alpha RGBA!
    let src = pixmap.data();
    let mut data = vec![0u8; (out_w as usize) * (out_h as usize) * 4];
    for (s, d) in src.chunks_exact(4).zip(data.chunks_exact_mut(4)) {
        let a = s[3];
        if a == 0 {
            d.copy_from_slice(&[0, 0, 0, 0]);
        } else if a == 255 {
            d.copy_from_slice(s);
        } else {
            let af = a as f32 / 255.0;
            d[0] = ((s[0] as f32 / af).round().clamp(0.0, 255.0)) as u8;
            d[1] = ((s[1] as f32 / af).round().clamp(0.0, 255.0)) as u8;
            d[2] = ((s[2] as f32 / af).round().clamp(0.0, 255.0)) as u8;
            d[3] = a;
        }
    }
    Ok((RgbaImage { width: out_w, height: out_h, data, f32_data: None }, [nat_w, nat_h]))
}

fn load_zip_merged_png(path: &Path) -> Result<(RgbaImage, [u32; 2]), String> {
    let f = File::open(path).map_err(|e| format!("Open archive failed: {e}"))?;
    let mut zip = ZipArchive::new(f).map_err(|e| format!("Invalid archive: {e}"))?;
    let mut png_bytes = Vec::new();
    let mut read_ok = false;
    if let Ok(mut e) = zip.by_name("mergedimage.png") {
        read_ok = e.read_to_end(&mut png_bytes).is_ok();
    }
    if !read_ok {
        png_bytes.clear();
        if let Ok(mut e) = zip.by_name("Thumbnails/thumbnail.png") {
            read_ok = e.read_to_end(&mut png_bytes).is_ok();
        }
    }
    if !read_ok || png_bytes.is_empty() {
        return Err("Archive has no mergedimage.png preview".to_string());
    }
    let dyn_img = image::load_from_memory(&png_bytes).map_err(|e| format!("Decode mergedimage.png: {e}"))?;
    let rgba = dyn_img.to_rgba8();
    let (w, h) = rgba.dimensions();
    Ok((RgbaImage { width: w, height: h, data: rgba.into_raw(), f32_data: None }, [w, h]))
}

fn load_via_magick(path: &Path) -> Result<(RgbaImage, [u32; 2]), String> {
    let out = Command::new("magick")
        .arg(path)
        .args(["-background", "none", "-layers", "merge", "png32:-"])
        .output()
        .map_err(|e| format!("ImageMagick (`magick`) needed for this format: {e}"))?;
    if !out.status.success() || out.stdout.is_empty() {
        return Err(format!(
            "Could not rasterize '{}' via ImageMagick: {}",
            path.display(),
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    let dyn_img = image::load_from_memory(&out.stdout).map_err(|e| format!("Decode PNG: {e}"))?;
    let rgba = dyn_img.to_rgba8();
    let (w, h) = rgba.dimensions();
    Ok((RgbaImage { width: w, height: h, data: rgba.into_raw(), f32_data: None }, [w, h]))
}

fn load_raster_with_orient(path: &Path) -> Result<(RgbaImage, [u32; 2]), String> {
    use image::ImageDecoder;
    let reader = image::ImageReader::open(path)
        .map_err(|e| e.to_string())?
        .with_guessed_format()
        .map_err(|e| e.to_string())?;
    let mut decoder = reader.into_decoder().map_err(|e| e.to_string())?;
    let orient = decoder
        .orientation()
        .unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut dyn_img = image::DynamicImage::from_decoder(decoder).map_err(|e| e.to_string())?;
    dyn_img.apply_orientation(orient);
    let rgba = dyn_img.to_rgba8();
    let (w, h) = rgba.dimensions();
    Ok((RgbaImage { width: w, height: h, data: rgba.into_raw(), f32_data: None }, [w, h]))
}

/// Loads & renders a Linked File Layer onto a canvas-sized `RgbaImage` (`doc_w × doc_h`),
/// applying scale, center offset, and rotation cleanly (vector-sharp for SVGs!).
pub fn render_file_layer(
    spec: &mut FileLayerSpec,
    doc_w: u32,
    doc_h: u32,
    depth: ColorDepth,
) -> Result<RgbaImage, String> {
    let path = Path::new(&spec.path);
    if !path.is_file() {
        return Err(format!("Linked file not found: {}", path.display()));
    }
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    let (mut src_img, nat_dims, already_scaled) = match ext.as_str() {
        "svg" => {
            let (img, nat) = load_svg_rgba(path, spec.scale)?;
            (img, nat, true)
        }
        "kra" | "ora" => {
            let (img, nat) = load_zip_merged_png(path)?;
            (img, nat, false)
        }
        "xcf" | "psd" => {
            let (img, nat) = load_via_magick(path)?;
            (img, nat, false)
        }
        _ => {
            let (img, nat) = load_raster_with_orient(path)?;
            (img, nat, false)
        }
    };

    spec.source_dims = nat_dims;
    spec.last_mtime_secs = file_mtime_secs(path);

    if !already_scaled && (spec.scale - 1.0).abs() > 0.005 {
        let tw = ((src_img.width as f32 * spec.scale).round() as u32).clamp(2, 8192);
        let th = ((src_img.height as f32 * spec.scale).round() as u32).clamp(2, 8192);
        src_img = src_img.resize_with_filter(tw, th, ResizeFilter::Lanczos3);
    }

    // Place `src_img` onto a transparent `doc_w × doc_h` canvas at `(doc_cx + offset_x, doc_cy + offset_y)` + rotation!
    let mut canvas = RgbaImage::new_transparent(doc_w, doc_h);
    let sw = src_img.width as usize;
    let sh = src_img.height as usize;
    let dw = doc_w as usize;
    let dh = doc_h as usize;
    let dst_cx = dw as f32 * 0.5 + spec.offset_x;
    let dst_cy = dh as f32 * 0.5 + spec.offset_y;
    let src_cx = sw as f32 * 0.5;
    let src_cy = sh as f32 * 0.5;

    if spec.angle_deg.abs() < 0.05 {
        // Fast exact copy (pixel-sharp for watermarks/logos!)
        let x0 = (dst_cx - src_cx).round() as i32;
        let y0 = (dst_cy - src_cy).round() as i32;
        for sy in 0..sh {
            let dy = y0 + sy as i32;
            if dy < 0 || dy >= dh as i32 {
                continue;
            }
            let dyu = dy as usize;
            let sx_start = (-x0).max(0) as usize;
            let sx_end = ((dw as i32 - x0).min(sw as i32)).max(0) as usize;
            if sx_start >= sx_end {
                continue;
            }
            let dx_start = (x0 + sx_start as i32) as usize;
            let len = (sx_end - sx_start) * 4;
            let s_off = (sy * sw + sx_start) * 4;
            let d_off = (dyu * dw + dx_start) * 4;
            canvas.data[d_off..d_off + len].copy_from_slice(&src_img.data[s_off..s_off + len]);
        }
    } else {
        // Smooth bilinear rotated placement
        let rad = (-spec.angle_deg).to_radians();
        let (ca, sa) = (rad.cos(), rad.sin());
        let bound_r = ((sw as f32 * 0.5).hypot(sh as f32 * 0.5) + 2.0).ceil();
        let min_x = ((dst_cx - bound_r).floor() as i32).max(0) as usize;
        let max_x = ((dst_cx + bound_r).ceil() as i32).min(dw as i32) as usize;
        let min_y = ((dst_cy - bound_r).floor() as i32).max(0) as usize;
        let max_y = ((dst_cy + bound_r).ceil() as i32).min(dh as i32) as usize;

        for dy in min_y..max_y {
            let py = dy as f32 + 0.5 - dst_cy;
            for dx in min_x..max_x {
                let px = dx as f32 + 0.5 - dst_cx;
                let rx = px * ca - py * sa + src_cx - 0.5;
                let ry = px * sa + py * ca + src_cy - 0.5;
                if rx < 0.0 || ry < 0.0 || rx >= (sw - 1) as f32 || ry >= (sh - 1) as f32 {
                    continue;
                }
                let x0 = rx.floor() as usize;
                let y0 = ry.floor() as usize;
                let x1 = (x0 + 1).min(sw - 1);
                let y1 = (y0 + 1).min(sh - 1);
                let fx = rx - x0 as f32;
                let fy = ry - y0 as f32;
                let i00 = (y0 * sw + x0) * 4;
                let i10 = (y0 * sw + x1) * 4;
                let i01 = (y1 * sw + x0) * 4;
                let i11 = (y1 * sw + x1) * 4;
                let di = (dy * dw + dx) * 4;
                for c in 0..4 {
                    let top = src_img.data[i00 + c] as f32 * (1.0 - fx) + src_img.data[i10 + c] as f32 * fx;
                    let bot = src_img.data[i01 + c] as f32 * (1.0 - fx) + src_img.data[i11 + c] as f32 * fx;
                    canvas.data[di + c] = (top * (1.0 - fy) + bot * fy + 0.5).clamp(0.0, 255.0) as u8;
                }
            }
        }
    }

    if depth.is_high_bit() {
        canvas.promote_f32();
    }
    Ok(canvas)
}
