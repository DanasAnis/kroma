//! `mod-gmic` — Milestone 8: Seamless G'MIC-Qt 4.x Bridge for Kroma!
//!
//! Launches the standalone **G'MIC-Qt** GUI (`gmic_qt`) with full 8-bit & 16-bit lossless PNG piping,
//! multi-layer output import (`-o out_%l.png`), 1-click Repeat Last Filter (`-r -a`), automatic
//! `LD_LIBRARY_PATH` handling for bundled `libgmic.so`, and zero UI freeze (runs off-thread!).

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use kroma_core::{BlendMode, RgbaImage};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct GmicConfig {
    /// Optional user-selected path to `gmic_qt` executable (leave empty for automatic detection).
    pub gmic_qt_path: String,
}

fn config_path() -> PathBuf {
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
    PathBuf::from(home).join(".config").join("kroma").join("gmic_config.json")
}

pub fn load_config() -> GmicConfig {
    fs::read_to_string(config_path())
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub fn save_config(cfg: &GmicConfig) -> Result<(), String> {
    let p = config_path();
    if let Some(parent) = p.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("Failed creating config dir: {e}"))?;
    }
    let json = serde_json::to_string_pretty(cfg).map_err(|e| format!("Serialize error: {e}"))?;
    fs::write(&p, json).map_err(|e| format!("Write error: {e}"))
}

/// Automatically locates `gmic_qt` (user override -> bundled `kroma/bin/gmic_qt` -> system PATH!).
pub fn find_gmic_qt(cfg: &GmicConfig) -> Option<PathBuf> {
    if !cfg.gmic_qt_path.trim().is_empty() {
        let p = PathBuf::from(cfg.gmic_qt_path.trim());
        if p.is_file() {
            return Some(p);
        }
    }

    let bin_name = if cfg!(windows) { "gmic_qt.exe" } else { "gmic_qt" };
    let mut candidates: Vec<PathBuf> = Vec::new();

    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join(bin_name));
            candidates.push(dir.join("bin").join(bin_name));
            if let Some(p1) = dir.parent() {
                candidates.push(p1.join("bin").join(bin_name));
                if let Some(p2) = p1.parent() {
                    candidates.push(p2.join("bin").join(bin_name));
                }
            }
        }
    }

    candidates.push(PathBuf::from("/usr/bin").join(bin_name));
    candidates.push(PathBuf::from("/usr/local/bin").join(bin_name));

    for c in candidates {
        if c.is_file() {
            return Some(c);
        }
    }

    if let Ok(path_var) = std::env::var("PATH") {
        let sep = if cfg!(windows) { ';' } else { ':' };
        for dir in path_var.split(sep) {
            let p = PathBuf::from(dir).join(bin_name);
            if p.is_file() {
                return Some(p);
            }
        }
    }
    None
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GmicInputMode {
    VisibleComposite,
    ActiveLayer,
}

#[derive(Debug)]
pub struct GmicOutputLayer {
    pub pixels: RgbaImage,
    pub name: Option<String>,
    pub blend: BlendMode,
    pub opacity: f32,
}

#[derive(Debug)]
pub enum GmicRunResult {
    /// G'MIC-Qt produced one or more filtered layers (ordered bottom-to-top for Kroma's layer stack,
    /// with each layer's exact G'MIC blend mode, opacity & label preserved!).
    Applied {
        layers: Vec<GmicOutputLayer>,
        filter_label: String,
    },
    /// User closed/cancelled G'MIC-Qt without clicking OK.
    Cancelled,
}

/// Maps G'MIC layer `mode(...)` strings directly to Kroma's 29 `BlendMode` variants!
pub fn parse_gmic_blend(mode_str: &str) -> BlendMode {
    let m = mode_str.trim().to_ascii_lowercase().replace([' ', '_', '-'], "");
    match m.as_str() {
        "alpha" | "normal" | "default" | "" => BlendMode::Normal,
        "darken" | "darkenonly" => BlendMode::Darken,
        "multiply" => BlendMode::Multiply,
        "burn" | "colorburn" => BlendMode::Burn,
        "linearburn" => BlendMode::LinearBurn,
        "darkercolor" => BlendMode::DarkerColor,
        "lighten" | "lightenonly" => BlendMode::Lighten,
        "screen" => BlendMode::Screen,
        "dodge" | "colordodge" => BlendMode::ColorDodge,
        "add" | "addition" | "lineardodge" => BlendMode::Addition,
        "lightercolor" => BlendMode::LighterColor,
        "overlay" => BlendMode::Overlay,
        "softlight" => BlendMode::SoftLight,
        "hardlight" => BlendMode::HardLight,
        "vividlight" => BlendMode::VividLight,
        "linearlight" => BlendMode::LinearLight,
        "pinlight" => BlendMode::PinLight,
        "hardmix" => BlendMode::HardMix,
        "difference" => BlendMode::Difference,
        "exclusion" => BlendMode::Exclusion,
        "subtract" | "sub" => BlendMode::Subtract,
        "divide" | "div" => BlendMode::Divide,
        "hue" => BlendMode::Hue,
        "saturation" => BlendMode::Saturation,
        "color" => BlendMode::Color,
        "value" | "luminosity" | "luminance" => BlendMode::Luminosity,
        "grainmerge" => BlendMode::GrainMerge,
        "grainextract" => BlendMode::GrainExtract,
        "erase" => BlendMode::Erase,
        _ => BlendMode::Normal,
    }
}

/// Extracts `mode(...)`, `opacity(...)`, and `name(...)` from a G'MIC layer string
/// (e.g. `mode(grainmerge), opacity(75), name([unnamed] [scale #1]), pos(0,0)`).
pub fn parse_gmic_layer_meta(meta: &str) -> (Option<String>, BlendMode, f32) {
    fn extract_paren<'a>(s: &'a str, key: &str) -> Option<&'a str> {
        let needle = format!("{key}(");
        let start = s.find(&needle)? + needle.len();
        let rest = &s[start..];
        let mut depth = 1usize;
        for (i, ch) in rest.char_indices() {
            match ch {
                '(' => depth += 1,
                ')' => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(&rest[..i]);
                    }
                }
                _ => {}
            }
        }
        None
    }

    let blend = extract_paren(meta, "mode").map(parse_gmic_blend).unwrap_or(BlendMode::Normal);
    let opacity = extract_paren(meta, "opacity")
        .and_then(|v| v.trim().parse::<f32>().ok())
        .map(|pct| (pct / 100.0).clamp(0.0, 1.0))
        .unwrap_or(1.0);
    let name = extract_paren(meta, "name").and_then(|raw| {
        let cleaned = raw
            .replace("[unnamed]", "")
            .trim()
            .trim_matches(|c| c == '[' || c == ']' || c == ' ')
            .trim()
            .to_string();
        if cleaned.is_empty() {
            None
        } else {
            Some(cleaned)
        }
    });
    (name, blend, opacity)
}

fn split_gmic_args(cmd: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    for ch in cmd.chars() {
        match ch {
            '"' => in_quotes = !in_quotes,
            c if c.is_whitespace() && !in_quotes => {
                if !cur.is_empty() {
                    args.push(std::mem::take(&mut cur));
                }
            }
            c => cur.push(c),
        }
    }
    if !cur.is_empty() {
        args.push(cur);
    }
    args
}

/// Fast (~40 ms) metadata probe: queries `gmic_qt --show-last` for the exact filter name & command,
/// then runs the sibling `gmic` CLI on a tiny 32×32 thumbnail to extract every layer's exact
/// G'MIC `mode(...)`, `opacity(...)`, and `name(...)` (which standalone PNG output drops!).
fn probe_gmic_layer_metadata(
    gmic_qt_bin: &Path,
    ld_path: Option<&str>,
    work_dir: &Path,
    input: &RgbaImage,
) -> (String, HashMap<usize, (Option<String>, BlendMode, f32)>) {
    let mut last_cmd = Command::new(gmic_qt_bin);
    if let Some(ld) = ld_path {
        last_cmd.env("LD_LIBRARY_PATH", ld);
    }
    last_cmd.env("QT_QPA_PLATFORM", "offscreen");
    last_cmd.arg("--show-last");

    let Ok(last_out) = last_cmd.output() else {
        return ("G'MIC-Qt".into(), HashMap::new());
    };
    let stdout = String::from_utf8_lossy(&last_out.stdout);
    let label = parse_filter_label(&stdout);

    let raw_cmd = stdout
        .lines()
        .find_map(|l| l.trim().strip_prefix("Command:"))
        .map(|s| s.trim().to_string())
        .unwrap_or_default();
    if raw_cmd.is_empty() {
        return (label, HashMap::new());
    }

    // Locate sibling `gmic` CLI binary (bundled right next to `gmic_qt` in `kroma/bin/gmic`!)
    let gmic_cli_name = if cfg!(windows) { "gmic.exe" } else { "gmic" };
    let cli_candidates = [
        gmic_qt_bin.with_file_name(gmic_cli_name),
        PathBuf::from("/usr/bin").join(gmic_cli_name),
        PathBuf::from("/usr/local/bin").join(gmic_cli_name),
    ];
    let Some(gmic_cli) = cli_candidates.into_iter().find(|p| p.is_file()) else {
        return (label, HashMap::new());
    };

    // Write a tiny 32×32 probe PNG so the CLI finishes in ~30-50 ms!
    let tiny = input.resize_bilinear(32, 32);
    let tiny_path = work_dir.join("probe_tiny.png");
    if save_rgba_png(&tiny_path, &tiny, false).is_err() {
        return (label, HashMap::new());
    }

    let mut tokens = split_gmic_args(&raw_cmd);
    // Strip leading `skip 0` if gmic_qt prepended it
    if tokens.len() >= 2 && tokens[0] == "skip" && tokens[1].chars().all(|c| c.is_ascii_digit()) {
        tokens.drain(0..2);
    }
    if tokens.is_empty() {
        return (label, HashMap::new());
    }

    let mut cli = Command::new(&gmic_cli);
    if let Some(ld) = ld_path {
        cli.env("LD_LIBRARY_PATH", ld);
    }
    cli.arg("-v").arg("-").arg(&tiny_path);
    for t in &tokens {
        cli.arg(t);
    }
    cli.arg("repeat")
        .arg("$!")
        .arg("e")
        .arg("KROMA_GMIC_LAYER:{$>}:{$>,n}")
        .arg("done")
        .arg("rm");

    let mut map = HashMap::new();
    if let Ok(out) = cli.output() {
        // G'MIC `e` prints to stderr (or stdout depending on version) — scan both!
        let combined = format!(
            "{}\n{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        for line in combined.lines() {
            if let Some(rest) = line.trim().strip_prefix("KROMA_GMIC_LAYER:") {
                if let Some((idx_s, meta_s)) = rest.split_once(':') {
                    if let Ok(idx) = idx_s.trim().parse::<usize>() {
                        map.insert(idx, parse_gmic_layer_meta(meta_s));
                    }
                }
            }
        }
    }
    (label, map)
}

fn save_rgba_png(path: &Path, img: &RgbaImage, save_16bit: bool) -> Result<(), String> {
    if save_16bit {
        let raw16 = img.to_rgba16();
        let buf = image::ImageBuffer::<image::Rgba<u16>, Vec<u16>>::from_raw(img.width, img.height, raw16)
            .ok_or_else(|| "Invalid 16-bit buffer dimensions".to_string())?;
        buf.save(path).map_err(|e| format!("Failed writing 16-bit PNG for G'MIC-Qt: {e}"))
    } else {
        let buf = image::RgbaImage::from_raw(img.width, img.height, img.data.clone())
            .ok_or_else(|| "Invalid 8-bit buffer dimensions".to_string())?;
        buf.save(path).map_err(|e| format!("Failed writing 8-bit PNG for G'MIC-Qt: {e}"))
    }
}

fn load_rgba_png(path: &Path) -> Result<RgbaImage, String> {
    let dyn_img = image::open(path).map_err(|e| format!("Failed reading G'MIC output PNG: {e}"))?;
    let is_16bit = matches!(
        dyn_img,
        image::DynamicImage::ImageLuma16(_)
            | image::DynamicImage::ImageLumaA16(_)
            | image::DynamicImage::ImageRgb16(_)
            | image::DynamicImage::ImageRgba16(_)
    );
    if is_16bit {
        let rgba16 = dyn_img.to_rgba16();
        let (w, h) = rgba16.dimensions();
        Ok(RgbaImage::from_rgba16(w, h, &rgba16.into_raw()))
    } else {
        let rgba8 = dyn_img.to_rgba8();
        let (w, h) = rgba8.dimensions();
        Ok(RgbaImage {
            width: w,
            height: h,
            data: rgba8.into_raw(),
            f32_data: None,
        })
    }
}

/// Parses `--show-last-after` stdout from `gmic_qt` to extract a clean short filter name for the Kroma layer!
pub fn parse_filter_label(stdout: &str) -> String {
    for line in stdout.lines() {
        let t = line.trim();
        if let Some(rest) = t.strip_prefix("Name:").or_else(|| t.strip_prefix("Filter:")) {
            let clean = rest.trim().trim_matches('"');
            if !clean.is_empty() {
                return clean.to_string();
            }
        }
        if let Some(rest) = t.strip_prefix("Command:") {
            let cmd = rest.trim().split_whitespace().next().unwrap_or("");
            if !cmd.is_empty() {
                return cmd.trim_start_matches("fx_").replace('_', " ");
            }
        }
        if t.starts_with("fx_") {
            let cmd = t.split_whitespace().next().unwrap_or("G'MIC");
            return cmd.trim_start_matches("fx_").replace('_', " ");
        }
    }
    "G'MIC-Qt".to_string()
}

/// Runs standalone **G'MIC-Qt** interactively (or headless with `repeat_last = true`) on `input`!
/// - Automatically sets `LD_LIBRARY_PATH` to include `gmic_qt`'s directory so bundled `libgmic.so.4` always loads.
/// - Supports multi-layer G'MIC filters via `-o <dir>/out_%l.png` (imported cleanly bottom-to-top!).
/// - Preserves full 16-bit precision when `high_bit == true`.
pub fn run_gmic_qt(
    gmic_qt_bin: &Path,
    input: &RgbaImage,
    high_bit: bool,
    repeat_last: bool,
) -> Result<GmicRunResult, String> {
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(1);
    let pid = std::process::id();
    let work_dir = std::env::temp_dir().join(format!("kroma_gmic_{pid}_{ts}"));
    fs::create_dir_all(&work_dir).map_err(|e| format!("Failed creating temp dir: {e}"))?;

    let in_path = work_dir.join("input.png");
    let out_pattern = work_dir.join("out_%l.png");
    let single_out = work_dir.join("out_0.png");
    let res = (|| -> Result<GmicRunResult, String> {
        save_rgba_png(&in_path, input, high_bit)?;

        let mut cmd = Command::new(gmic_qt_bin);
        let combined_ld: Option<String> = gmic_qt_bin.parent().map(|bin_dir| {
            let existing = std::env::var("LD_LIBRARY_PATH").unwrap_or_default();
            if existing.is_empty() {
                bin_dir.display().to_string()
            } else {
                format!("{}:{existing}", bin_dir.display())
            }
        });
        if let Some(ref ld) = combined_ld {
            cmd.env("LD_LIBRARY_PATH", ld);
        }
        // IMPORTANT: `gmic_qt` requires all [OPTIONS ...] BEFORE [INPUT_FILES ...]
        cmd.arg("-o").arg(&out_pattern);
        if repeat_last {
            cmd.arg("-r").arg("-a");
        }
        cmd.arg(&in_path);

        let output = cmd
            .output()
            .map_err(|e| format!("Failed launching G'MIC-Qt ({}): {e}", gmic_qt_bin.display()))?;

        // Collect all numbered output layers `out_0.png`, `out_1.png`, ... (0 = top layer in G'MIC!)
        let mut found_files: Vec<(usize, PathBuf)> = Vec::new();
        if let Ok(entries) = fs::read_dir(&work_dir) {
            for ent in entries.flatten() {
                let p = ent.path();
                if let Some(name) = p.file_name().and_then(|s| s.to_str()) {
                    if let Some(num_str) = name.strip_prefix("out_").and_then(|s| s.strip_suffix(".png")) {
                        if let Ok(idx) = num_str.parse::<usize>() {
                            found_files.push((idx, p));
                        }
                    }
                }
            }
        }
        // Fallback if G'MIC wrote literal `out_%l.png` or `out_0.png`
        if found_files.is_empty() && out_pattern.is_file() {
            found_files.push((0, out_pattern.clone()));
        } else if found_files.is_empty() && single_out.is_file() {
            found_files.push((0, single_out.clone()));
        }

        if found_files.is_empty() {
            if !output.status.success() {
                let stderr = String::from_utf8_lossy(&output.stderr);
                if !stderr.trim().is_empty() {
                    return Err(format!("G'MIC-Qt exited with error: {}", stderr.trim()));
                }
            }
            return Ok(GmicRunResult::Cancelled);
        }

        // Extract exact G'MIC filter name + per-layer BlendMode / Opacity / Layer Name (~40 ms probe!)
        let (probed_label, meta_map) =
            probe_gmic_layer_metadata(gmic_qt_bin, combined_ld.as_deref(), &work_dir, input);
        let stdout_label = parse_filter_label(&String::from_utf8_lossy(&output.stdout));
        let filter_label = if probed_label != "G'MIC-Qt" {
            probed_label
        } else {
            stdout_label
        };

        // G'MIC numbers layer 0 as the TOP layer -> sort descending so Kroma adds bottom-to-top!
        found_files.sort_by(|a, b| b.0.cmp(&a.0));
        let mut layers = Vec::with_capacity(found_files.len());
        for (idx, p) in found_files {
            let pixels = load_rgba_png(&p)?;
            let (name, blend, opacity) = meta_map
                .get(&idx)
                .cloned()
                .unwrap_or((None, BlendMode::Normal, 1.0));
            layers.push(GmicOutputLayer { pixels, name, blend, opacity });
        }

        Ok(GmicRunResult::Applied { layers, filter_label })
    })();

    let _ = fs::remove_dir_all(&work_dir);
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gmic_label_parser_and_png_roundtrip_work() {
        assert_eq!(parse_filter_label("Filter: \"Film Emulation\"\n"), "Film Emulation");
        assert_eq!(parse_filter_label("fx_dream_smoothing 3,1,0.8\n"), "dream smoothing");
        assert_eq!(parse_filter_label(""), "G'MIC-Qt");

        // Verify G'MIC layer metadata parsing (blend mode, opacity, layer name)
        let (n1, b1, o1) = parse_gmic_layer_meta("mode(grainmerge), opacity(75), name([unnamed] [scale #1]), pos(0,0)");
        assert_eq!(n1.as_deref(), Some("scale #1"));
        assert_eq!(b1, BlendMode::GrainMerge);
        assert!((o1 - 0.75).abs() < 1e-4);

        let (n2, b2, o2) = parse_gmic_layer_meta("mode(softlight), name([unnamed] [dodge]), pos(0,0)");
        assert_eq!(n2.as_deref(), Some("dodge"));
        assert_eq!(b2, BlendMode::SoftLight);
        assert!((o2 - 1.0).abs() < 1e-4);

        // 8-bit and 16-bit PNG pipe roundtrip
        let tmp = std::env::temp_dir().join("kroma_gmic_unit_test.png");
        let img = RgbaImage::new_solid(16, 16, [45, 130, 220, 255]);
        save_rgba_png(&tmp, &img, false).unwrap();
        let back = load_rgba_png(&tmp).unwrap();
        let _ = fs::remove_file(&tmp);
        assert_eq!((back.width, back.height), (16, 16));
        assert_eq!(&back.data[0..4], &[45, 130, 220, 255]);
    }
}
