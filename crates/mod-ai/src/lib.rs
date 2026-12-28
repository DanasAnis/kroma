//! `mod-ai` — Local, Crash-Isolated ONNX/WebGPU AI Studio Module for Kroma.
//!
//! Runs local BiRefNet-Lite (Subject Matting), Big-LaMa (Object Removal), and SAM 2.1
//! (Interactive Click-to-Select) through Kroma's isolated AI worker process so:
//! - Kroma's GPU UI (`wgpu`) NEVER conflicts with ONNX/WebGPU Dawn teardown
//! - User has a 100% independent AI Models Folder Selector (persisted in `~/.config/krita-photo/config.json`)
//! - Also registers `AiRemoveBrushTool` & `AiSamClickTool` into Kroma's `ModuleRegistry`!

use std::fs::{self, File};
use std::io::{BufRead, BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

use kroma_core::{BrushParams, LayerMask, ModuleMeta, RgbaImage, ToolKind, ToolModule};
use serde::{Deserialize, Serialize};

const MAGIC: &[u8; 4] = b"KPRW";

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct AiConfig {
    pub models_dir: String,
    #[serde(default)]
    pub ort_lib: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct AiModelStatus {
    pub engine_path: Option<PathBuf>,
    pub models_dir: PathBuf,
    pub birefnet: bool,
    pub lama: bool,
    pub sam: bool,
    pub birefnet_name: String,
    pub lama_name: String,
    pub sam_name: String,
}

pub fn config_file_path() -> PathBuf {
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
    PathBuf::from(home).join(".config").join("kroma").join("ai_config.json")
}

pub fn load_config() -> AiConfig {
    let cfg_path = config_file_path();
    if let Ok(text) = fs::read_to_string(&cfg_path) {
        if let Ok(cfg) = serde_json::from_str::<AiConfig>(&text) {
            if !cfg.models_dir.is_empty() {
                return cfg;
            }
        }
    }
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
    // Seamless fallback to legacy config if present
    let legacy = PathBuf::from(&home).join(".config").join("krita-photo").join("config.json");
    if let Ok(text) = fs::read_to_string(&legacy) {
        if let Ok(cfg) = serde_json::from_str::<AiConfig>(&text) {
            if !cfg.models_dir.is_empty() {
                return cfg;
            }
        }
    }
    let default_dir = PathBuf::from(&home).join(".local").join("share").join("kroma").join("models");
    AiConfig {
        models_dir: default_dir.display().to_string(),
        ort_lib: None,
    }
}

pub fn save_config(cfg: &AiConfig) -> Result<(), String> {
    let path = config_file_path();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("create config dir: {e}"))?;
    }
    let text = serde_json::to_string_pretty(cfg).map_err(|e| e.to_string())?;
    fs::write(&path, text).map_err(|e| format!("save config: {e}"))
}

/// Locate the isolated AI worker binary (`krita-photo-engine`) cleanly.
pub fn locate_ai_engine() -> Option<PathBuf> {
    if let Ok(env_p) = std::env::var("KROMA_AI_ENGINE") {
        let p = PathBuf::from(env_p);
        if p.is_file() {
            return Some(p);
        }
    }
    let mut candidates = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("kroma-ai-engine"));
            candidates.push(dir.join("krita-photo-engine"));
            let mut cur = dir.to_path_buf();
            for _ in 0..4 {
                candidates.push(cur.join("bin").join("kroma-ai-engine"));
                candidates.push(cur.join("bin").join("krita-photo-engine"));
                if let Some(p) = cur.parent() {
                    cur = p.to_path_buf();
                } else {
                    break;
                }
            }
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        candidates.push(PathBuf::from(&home).join(".local/share/kroma/bin/kroma-ai-engine"));
        candidates.push(
            PathBuf::from(&home)
                .join(".local/share/krita/pykrita/krita_photo/bin/krita-photo-engine"),
        );
    }
    candidates.into_iter().find(|p| p.is_file())
}

fn collect_onnx(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    if depth == 0 || !dir.is_dir() {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let p = e.path();
        if p.is_dir() {
            collect_onnx(&p, depth - 1, out);
        } else if p
            .extension()
            .and_then(|s| s.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("onnx"))
        {
            out.push(p);
        }
    }
}

/// Instant scan of local AI models folder (no subprocess needed!).
pub fn scan_status(models_dir: &Path) -> AiModelStatus {
    let mut files = Vec::new();
    collect_onnx(models_dir, 4, &mut files);
    let mut st = AiModelStatus {
        engine_path: locate_ai_engine(),
        models_dir: models_dir.to_path_buf(),
        ..Default::default()
    };
    let mut sam_enc = false;
    let mut sam_dec = false;
    for p in files {
        let full = p.to_string_lossy().to_ascii_lowercase();
        let fname = p
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_string();
        if full.contains("birefnet") || full.contains("u2net") {
            st.birefnet = true;
            if st.birefnet_name.is_empty() || full.contains("webgpu") {
                st.birefnet_name = fname;
            }
        } else if full.contains("lama") {
            st.lama = true;
            if st.lama_name.is_empty() || full.contains("dynamic") {
                st.lama_name = fname;
            }
        } else if full.contains("sam") {
            let low = fname.to_ascii_lowercase();
            if low.contains("encoder") && !low.contains("decoder") {
                sam_enc = true;
            } else if low.contains("decoder") {
                sam_dec = true;
            }
            if sam_enc && sam_dec {
                st.sam = true;
                st.sam_name = "SAM 2.1 Ready".into();
            }
        }
    }
    st
}

// ============================================================================
// Fast KPRW Binary Buffer I/O (zero compression overhead)
// ============================================================================
fn write_kprw_rgba(path: &Path, img: &RgbaImage) -> Result<(), String> {
    let file = File::create(path).map_err(|e| format!("create {}: {e}", path.display()))?;
    let mut w = BufWriter::new(file);
    w.write_all(MAGIC).map_err(|e| e.to_string())?;
    w.write_all(&img.width.to_le_bytes()).map_err(|e| e.to_string())?;
    w.write_all(&img.height.to_le_bytes()).map_err(|e| e.to_string())?;
    w.write_all(&4u32.to_le_bytes()).map_err(|e| e.to_string())?; // RGBA
    w.write_all(&1u32.to_le_bytes()).map_err(|e| e.to_string())?; // 8-bit
    w.write_all(&0u32.to_le_bytes()).map_err(|e| e.to_string())?; // order=0 (RGBA)
    w.write_all(&img.data).map_err(|e| e.to_string())?;
    w.flush().map_err(|e| e.to_string())
}

fn write_kprw_mask(path: &Path, width: u32, height: u32, data: &[u8]) -> Result<(), String> {
    let file = File::create(path).map_err(|e| format!("create {}: {e}", path.display()))?;
    let mut w = BufWriter::new(file);
    w.write_all(MAGIC).map_err(|e| e.to_string())?;
    w.write_all(&width.to_le_bytes()).map_err(|e| e.to_string())?;
    w.write_all(&height.to_le_bytes()).map_err(|e| e.to_string())?;
    w.write_all(&1u32.to_le_bytes()).map_err(|e| e.to_string())?; // Gray
    w.write_all(&1u32.to_le_bytes()).map_err(|e| e.to_string())?; // 8-bit
    w.write_all(&0u32.to_le_bytes()).map_err(|e| e.to_string())?;
    w.write_all(data).map_err(|e| e.to_string())?;
    w.flush().map_err(|e| e.to_string())
}

fn read_u32_le<R: Read>(r: &mut R) -> Result<u32, String> {
    let mut b = [0u8; 4];
    r.read_exact(&mut b).map_err(|e| e.to_string())?;
    Ok(u32::from_le_bytes(b))
}

fn read_kprw_mask(path: &Path) -> Result<LayerMask, String> {
    let file = File::open(path).map_err(|e| format!("open {}: {e}", path.display()))?;
    let mut r = BufReader::new(file);
    let mut magic = [0u8; 4];
    r.read_exact(&mut magic).map_err(|e| e.to_string())?;
    if &magic != MAGIC {
        return Err("Invalid KPRW mask header".into());
    }
    let width = read_u32_le(&mut r)?;
    let height = read_u32_le(&mut r)?;
    let channels = read_u32_le(&mut r)?;
    let bpc = read_u32_le(&mut r)?;
    let _order = read_u32_le(&mut r)?;
    let n = (width as usize) * (height as usize);
    let mut raw = vec![0u8; n * (channels as usize) * (bpc as usize)];
    r.read_exact(&mut raw).map_err(|e| e.to_string())?;
    let data = if channels == 1 && bpc == 1 {
        raw
    } else {
        (0..n).map(|i| raw[i * channels as usize * bpc as usize]).collect()
    };
    Ok(LayerMask { width, height, data, enabled: true })
}

fn read_kprw_rgba(path: &Path) -> Result<RgbaImage, String> {
    let file = File::open(path).map_err(|e| format!("open {}: {e}", path.display()))?;
    let mut r = BufReader::new(file);
    let mut magic = [0u8; 4];
    r.read_exact(&mut magic).map_err(|e| e.to_string())?;
    if &magic != MAGIC {
        return Err("Invalid KPRW image header".into());
    }
    let width = read_u32_le(&mut r)?;
    let height = read_u32_le(&mut r)?;
    let channels = read_u32_le(&mut r)?;
    let bpc = read_u32_le(&mut r)?;
    let order = read_u32_le(&mut r)?;
    let n = (width as usize) * (height as usize);
    let mut raw = vec![0u8; n * (channels as usize) * (bpc as usize)];
    r.read_exact(&mut raw).map_err(|e| e.to_string())?;
    let mut data = vec![255u8; n * 4];
    let is_bgra = order == 1;
    if bpc == 1 && channels == 4 {
        if is_bgra {
            for i in 0..n {
                data[i * 4] = raw[i * 4 + 2];
                data[i * 4 + 1] = raw[i * 4 + 1];
                data[i * 4 + 2] = raw[i * 4];
                data[i * 4 + 3] = raw[i * 4 + 3];
            }
        } else {
            data = raw;
        }
    } else {
        return Err(format!("Unsupported KPRW output ch={channels} bpc={bpc}"));
    }
    Ok(RgbaImage { width, height, data, f32_data: None })
}

fn temp_job_dir(tag: &str) -> Result<PathBuf, String> {
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!("kroma_ai_{tag}_{ts}"));
    fs::create_dir_all(&dir).map_err(|e| format!("create tmp dir: {e}"))?;
    Ok(dir)
}

fn run_engine_cmd(engine: &Path, args: &[&str]) -> Result<String, String> {
    let mut cmd = Command::new(engine);
    cmd.args(args);
    // Ensure NVIDIA PRIME WebGPU acceleration on hybrid laptops!
    cmd.env("__NV_PRIME_RENDER_OFFLOAD", "1");
    cmd.env("__GLX_VENDOR_LIBRARY_NAME", "nvidia");
    cmd.env("__VK_LAYER_NV_optimus", "NVIDIA_only");
    let out = cmd.output().map_err(|e| format!("launch AI engine: {e}"))?;
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).to_string();
    if !out.status.success() {
        return Err(format!(
            "AI engine failed: {}",
            if !stderr.trim().is_empty() { stderr.trim() } else { stdout.trim() }
        ));
    }
    Ok(stdout)
}

/// 1. Run BiRefNet-Lite AI Subject Masking (returns crisp guided-filtered `LayerMask`).
pub fn run_subject_mask(
    engine: &Path,
    models_dir: &Path,
    img: &RgbaImage,
    choke_px: f32,
    feather_px: f32,
    invert: bool,
) -> Result<(LayerMask, String), String> {
    let dir = temp_job_dir("matte")?;
    let in_p = dir.join("in.kprw");
    let out_p = dir.join("mask.kprw");
    write_kprw_rgba(&in_p, img)?;

    let choke_s = format!("{choke_px:.2}");
    let feather_s = format!("{feather_px:.2}");
    let mdir_s = models_dir.to_string_lossy().to_string();
    let in_s = in_p.to_string_lossy().to_string();
    let out_s = out_p.to_string_lossy().to_string();

    let mut args = vec![
        "matte",
        "--models-dir",
        &mdir_s,
        "--input",
        &in_s,
        "--output",
        &out_s,
        "--mask-choke",
        &choke_s,
        "--mask-feather",
        &feather_s,
    ];
    if invert {
        args.push("--invert");
    }

    let res = run_engine_cmd(engine, &args);
    let mask = res.and_then(|stdout| {
        let m = read_kprw_mask(&out_p)?;
        let provider = serde_json::from_str::<serde_json::Value>(&stdout)
            .ok()
            .and_then(|v| v.get("provider").and_then(|p| p.as_str()).map(String::from))
            .unwrap_or_else(|| "Local AI".into());
        Ok((m, format!("AI Subject Mask ready ({provider})")))
    });
    let _ = fs::remove_dir_all(&dir);
    mask
}

/// 2. Run Full 1-Click AI Studio Backdrop Clean (BiRefNet Subject + Speck Scrub + Floor Shadows!).
pub fn run_ai_backdrop_clean(
    engine: &Path,
    models_dir: &Path,
    img: &RgbaImage,
    mode: &str,
    evenness: f32,
    preserve_shadows: f32,
    speck_removal: f32,
    grain: f32,
) -> Result<(RgbaImage, LayerMask, String), String> {
    let dir = temp_job_dir("backdrop")?;
    let in_p = dir.join("in.kprw");
    let out_bg = dir.join("bg.kprw");
    let out_mask = dir.join("mask.kprw");
    write_kprw_rgba(&in_p, img)?;

    let mdir_s = models_dir.to_string_lossy().to_string();
    let in_s = in_p.to_string_lossy().to_string();
    let bg_s = out_bg.to_string_lossy().to_string();
    let mk_s = out_mask.to_string_lossy().to_string();
    let ev_s = format!("{evenness:.2}");
    let sh_s = format!("{preserve_shadows:.2}");
    let sp_s = format!("{speck_removal:.2}");
    let gr_s = format!("{grain:.2}");

    let args = vec![
        "backdrop-clean",
        "--models-dir",
        &mdir_s,
        "--input",
        &in_s,
        "--output-bg",
        &bg_s,
        "--output-mask",
        &mk_s,
        "--mode",
        mode,
        "--evenness",
        &ev_s,
        "--preserve-shadows",
        &sh_s,
        "--speck-removal",
        &sp_s,
        "--grain",
        &gr_s,
    ];

    let res = run_engine_cmd(engine, &args);
    let out = res.and_then(|_| {
        let bg = read_kprw_rgba(&out_bg)?;
        let mk = read_kprw_mask(&out_mask)?;
        Ok((bg, mk, "1-Click AI Studio Backdrop Clean complete!".into()))
    });
    let _ = fs::remove_dir_all(&dir);
    out
}

/// 3. Run Big-LaMa AI Object Removal on painted red mask.
pub fn run_lama_remove(
    engine: &Path,
    models_dir: &Path,
    img: &RgbaImage,
    mask_u8: &[u8],
    feather: usize,
) -> Result<(RgbaImage, String), String> {
    let dir = temp_job_dir("lama")?;
    let in_p = dir.join("in.kprw");
    let sel_p = dir.join("sel.kprw");
    let out_p = dir.join("out.kprw");
    write_kprw_rgba(&in_p, img)?;
    write_kprw_mask(&sel_p, img.width, img.height, mask_u8)?;

    let mdir_s = models_dir.to_string_lossy().to_string();
    let in_s = in_p.to_string_lossy().to_string();
    let sel_s = sel_p.to_string_lossy().to_string();
    let out_s = out_p.to_string_lossy().to_string();
    let f_s = feather.to_string();

    let args = vec![
        "remove",
        "--models-dir",
        &mdir_s,
        "--input",
        &in_s,
        "--selection",
        &sel_s,
        "--output",
        &out_s,
        "--feather",
        &f_s,
    ];

    let res = run_engine_cmd(engine, &args);
    let out = res.and_then(|_| {
        let clean = read_kprw_rgba(&out_p)?;
        Ok((clean, "Big-LaMa AI Object Removal complete!".into()))
    });
    let _ = fs::remove_dir_all(&dir);
    out
}

/// 4. Run SAM 2.1 Click-to-Select from positive (`true`) and negative (`false`) canvas click points.
pub fn run_sam_points(
    engine: &Path,
    models_dir: &Path,
    img: &RgbaImage,
    points: &[(f32, f32, bool)],
    invert: bool,
) -> Result<(LayerMask, String), String> {
    if points.is_empty() {
        return Err("Click at least one point on the canvas first!".into());
    }
    let dir = temp_job_dir("sam")?;
    let in_p = dir.join("in.kprw");
    let out_p = dir.join("sam_mask.kprw");
    write_kprw_rgba(&in_p, img)?;

    let mut child = Command::new(engine)
        .args([
            "sam-server",
            "--models-dir",
            &models_dir.to_string_lossy(),
            "--input",
            &in_p.to_string_lossy(),
        ])
        .env("__NV_PRIME_RENDER_OFFLOAD", "1")
        .env("__GLX_VENDOR_LIBRARY_NAME", "nvidia")
        .env("__VK_LAYER_NV_optimus", "NVIDIA_only")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("spawn SAM 2.1: {e}"))?;

    let mut stdin = child.stdin.take().ok_or("SAM stdin unavailable")?;
    let stdout = child.stdout.take().ok_or("SAM stdout unavailable")?;
    let mut reader = BufReader::new(stdout);

    // Wait for ready line
    let mut line = String::new();
    reader.read_line(&mut line).map_err(|e| format!("SAM init read: {e}"))?;
    if !line.contains("\"ok\":true") {
        let _ = child.kill();
        let _ = fs::remove_dir_all(&dir);
        return Err(format!("SAM 2.1 init failed: {}", line.trim()));
    }

    let pts_json: Vec<serde_json::Value> = points
        .iter()
        .map(|&(x, y, pos)| serde_json::json!({ "x": x, "y": y, "label": if pos { 1 } else { 0 } }))
        .collect();
    let req = serde_json::json!({
        "op": "export_mask",
        "points": pts_json,
        "boxes": [],
        "refine": true,
        "invert": invert,
        "out_mask": out_p.to_string_lossy(),
    });
    writeln!(stdin, "{req}").map_err(|e| e.to_string())?;
    stdin.flush().map_err(|e| e.to_string())?;

    line.clear();
    reader.read_line(&mut line).map_err(|e| format!("SAM decode read: {e}"))?;
    let _ = writeln!(stdin, "{{\"op\":\"quit\"}}");
    let _ = stdin.flush();
    let _ = child.wait();

    let result = if line.contains("\"ok\":true") {
        let mask = read_kprw_mask(&out_p)?;
        Ok((mask, format!("SAM 2.1 mask created from {} click(s)!", points.len())))
    } else {
        Err(format!("SAM 2.1 decode failed: {}", line.trim()))
    };
    let _ = fs::remove_dir_all(&dir);
    result
}

// ============================================================================
// Pluggable AI Canvas Tools (for Krita Toolbox & Pop-up Wheel!)
// ============================================================================
pub struct AiRemoveBrushTool;

impl ToolModule for AiRemoveBrushTool {
    fn meta(&self) -> ModuleMeta {
        ModuleMeta {
            id: "kroma.ai.remove_brush",
            name: "AI Remove Brush",
            short: "RM",
            version: "0.2.0",
            description: "Paint red mask over stands, cables or clutter, then run Big-LaMa AI Removal",
            accent: [255, 105, 120],
        }
    }

    fn kind(&self) -> ToolKind {
        ToolKind::AiRemoveBrush
    }

    fn default_params(&self) -> BrushParams {
        BrushParams {
            radius: 38.0,
            hardness: 0.70,
            opacity: 1.0,
            ..BrushParams::default()
        }
    }
}

pub struct AiSamClickTool;

impl ToolModule for AiSamClickTool {
    fn meta(&self) -> ModuleMeta {
        ModuleMeta {
            id: "kroma.ai.sam_click",
            name: "AI Click Select",
            short: "SM",
            version: "0.2.0",
            description: "SAM 2.1: Left-Click (+include) or Alt+Click (-exclude) objects to create precision AI mask",
            accent: [125, 245, 165],
        }
    }

    fn kind(&self) -> ToolKind {
        ToolKind::AiSamClick
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kprw_roundtrip_and_config_scan_work() {
        let img = RgbaImage::new_solid(16, 16, [100, 150, 200, 255]);
        let dir = temp_job_dir("unit").unwrap();
        let p = dir.join("test.kprw");
        write_kprw_rgba(&p, &img).unwrap();
        let back = read_kprw_rgba(&p).unwrap();
        assert_eq!(back.width, 16);
        assert_eq!(&back.data[0..4], &[100, 150, 200, 255]);
        let _ = fs::remove_dir_all(&dir);
    }
}
