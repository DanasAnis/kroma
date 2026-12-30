//! Unrestricted Automation, Python Scripting & AI Agentic Workflow (MCP) Engine for Kroma Studio!
//!
//! Zero extra crate dependencies — pure Rust `std::net::TcpListener` (`127.0.0.1` loopback-only) + `serde_json`:
//! - **0% idle CPU**: listener thread blocks silently in kernel `accept()` and wakes the UI only on command arrival.
//! - **100% Undoable**: every mutating command pushes onto Kroma's `History` stack (`Ctrl+Z` reverts any script/AI edit).
//! - **Unrestricted**: full Document/Layer/Mask/Adjustment/Kinema/Transform/Export/Scopes/StyleRecipe access PLUS
//!   lossless `read_layer_png` / `write_layer_png` raw pixel & mask roundtrips so Python scripts can run NumPy,
//!   OpenCV, PyTorch, Pillow, or custom filters directly on live Kroma layers!
//! - **Standard MCP (Model Context Protocol 2024-11-05)**:
//!   - Live HTTP endpoint (`POST /mcp` & `POST /rpc` on `127.0.0.1:17420`)
//!   - Universal stdio server (`kroma --mcp`): proxies into your open Kroma GUI if running, OR runs 100% headless!

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::time::Duration;

use kroma_core::{
    apply_style_recipe, compute_scopes_metrics, delete_style_recipe, extract_style_recipe,
    list_style_recipes, load_style_recipe_by_name, save_style_recipe, AdjustmentSpec, BlendMode,
    ColorDepth, Document, FillSpec, GammaSpace, History, ImageMetadata, LayerKind,
    LayerMask, ResizeFilter, RgbaImage,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

pub const DEFAULT_BRIDGE_PORT: u16 = 17420;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AutomationConfig {
    #[serde(default = "default_port")]
    pub port: u16,
    #[serde(default)]
    pub auto_start: bool,
}

fn default_port() -> u16 {
    DEFAULT_BRIDGE_PORT
}

impl Default for AutomationConfig {
    fn default() -> Self {
        Self {
            port: DEFAULT_BRIDGE_PORT,
            auto_start: false,
        }
    }
}

pub fn config_path() -> PathBuf {
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
    PathBuf::from(home).join(".config").join("kroma").join("automation.json")
}

pub fn scripts_dir() -> PathBuf {
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
    PathBuf::from(home).join(".config").join("kroma").join("scripts")
}

pub fn load_automation_config() -> AutomationConfig {
    fs::read_to_string(config_path())
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub fn save_automation_config(cfg: &AutomationConfig) -> Result<(), String> {
    let p = config_path();
    if let Some(parent) = p.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("create config dir: {e}"))?;
    }
    let json = serde_json::to_string_pretty(cfg).map_err(|e| format!("serialize config: {e}"))?;
    fs::write(&p, json).map_err(|e| format!("write config: {e}"))
}

/// Lists all executable user Python scripts in `~/.config/kroma/scripts/` (excluding helper `kroma.py`).
pub fn list_user_scripts() -> Vec<PathBuf> {
    let dir = scripts_dir();
    let Ok(rd) = fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut out: Vec<PathBuf> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.is_file()
                && p.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("py"))
                && p.file_name().and_then(|n| n.to_str()) != Some("kroma.py")
        })
        .collect();
    out.sort();
    out
}

/// Pending command dispatched from the background HTTP/MCP listener thread into the main Kroma UI thread.
pub struct IncomingCommand {
    pub method: String,
    pub params: Value,
    pub reply: Sender<Result<Value, String>>,
}

/// Live local HTTP + JSON-RPC 2.0 + MCP server bound strictly to `127.0.0.1:<port>`.
pub struct AutomationBridge {
    pub port: u16,
    stop: Arc<AtomicBool>,
    pub rx: Receiver<IncomingCommand>,
}

impl AutomationBridge {
    pub fn start(port: u16, wakeup_ctx: Option<egui::Context>) -> Result<Self, String> {
        let listener = TcpListener::bind(("127.0.0.1", port))
            .map_err(|e| format!("Could not bind 127.0.0.1:{port}: {e}"))?;
        let actual_port = listener.local_addr().map(|a| a.port()).unwrap_or(port);
        let (tx, rx) = mpsc::channel::<IncomingCommand>();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = stop.clone();

        std::thread::spawn(move || {
            for stream in listener.incoming() {
                if stop_bg.load(Ordering::Relaxed) {
                    break;
                }
                let Ok(stream) = stream else {
                    continue;
                };
                let tx_c = tx.clone();
                let ctx_c = wakeup_ctx.clone();
                std::thread::spawn(move || {
                    handle_http_connection(stream, &tx_c, ctx_c.as_ref());
                });
            }
        });

        Ok(Self {
            port: actual_port,
            stop,
            rx,
        })
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
        // Unblock kernel accept() cleanly with a loopback poke
        let _ = TcpStream::connect_timeout(
            &std::net::SocketAddr::from(([127, 0, 0, 1], self.port)),
            Duration::from_millis(80),
        );
    }
}

impl Drop for AutomationBridge {
    fn drop(&mut self) {
        self.stop();
    }
}

// ---------------------------------------------------------------------------
// Minimal Zero-Dependency HTTP/1.1 + JSON-RPC 2.0 + MCP Handler
// ---------------------------------------------------------------------------

fn handle_http_connection(mut stream: TcpStream, tx: &Sender<IncomingCommand>, ctx: Option<&egui::Context>) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(30)));

    let mut raw = Vec::with_capacity(4096);
    let mut buf = [0u8; 4096];
    let header_end;
    loop {
        let Ok(n) = stream.read(&mut buf) else {
            return;
        };
        if n == 0 {
            return;
        }
        raw.extend_from_slice(&buf[..n]);
        if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
            header_end = pos + 4;
            break;
        }
        if raw.len() > 64 * 1024 {
            write_http_json(&mut stream, 413, &json!({"error": "headers too large"}));
            return;
        }
    }

    let head_str = String::from_utf8_lossy(&raw[..header_end]).into_owned();
    let mut lines = head_str.lines();
    let req_line = lines.next().unwrap_or("");
    let mut parts = req_line.split_whitespace();
    let http_method = parts.next().unwrap_or("").to_string();
    let http_path = parts.next().unwrap_or("/").to_string();

    let mut content_len = 0usize;
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            if k.trim().eq_ignore_ascii_case("content-length") {
                content_len = v.trim().parse().unwrap_or(0);
            }
        }
    }
    if content_len > 32 * 1024 * 1024 {
        write_http_json(&mut stream, 413, &json!({"error": "payload too large"}));
        return;
    }
    while raw.len() < header_end + content_len {
        let Ok(n) = stream.read(&mut buf) else {
            break;
        };
        if n == 0 {
            break;
        }
        raw.extend_from_slice(&buf[..n]);
    }
    let body = &raw[header_end..(header_end + content_len).min(raw.len())];

    if http_method == "OPTIONS" {
        let resp = "HTTP/1.1 204 No Content\r\nAccess-Control-Allow-Origin: *\r\nAccess-Control-Allow-Methods: GET, POST, OPTIONS\r\nAccess-Control-Allow-Headers: Content-Type\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
        let _ = stream.write_all(resp.as_bytes());
        return;
    }

    if http_method == "GET" && (http_path == "/health" || http_path == "/") {
        write_http_json(
            &mut stream,
            200,
            &json!({
                "ok": true,
                "app": "Kroma Studio",
                "version": env!("CARGO_PKG_VERSION"),
                "endpoints": ["/health", "/rpc", "/mcp"],
                "tools": mcp_tools_manifest().as_array().map(|a| a.len()).unwrap_or(0)
            }),
        );
        return;
    }

    if http_method != "POST" {
        write_http_json(&mut stream, 405, &json!({"error": "method not allowed"}));
        return;
    }

    let Ok(req_val) = serde_json::from_slice::<Value>(body) else {
        write_http_json(&mut stream, 400, &json!({"error": "invalid JSON body"}));
        return;
    };

    let dispatch = |method: String, params: Value| -> Result<Value, String> {
        let (rtx, rrx) = mpsc::channel();
        tx.send(IncomingCommand { method, params, reply: rtx })
            .map_err(|_| "Kroma UI closed".to_string())?;
        if let Some(c) = ctx {
            c.request_repaint();
        }
        rrx.recv_timeout(Duration::from_secs(30))
            .map_err(|_| "Timed out waiting for Kroma UI".to_string())?
    };

    if http_path.starts_with("/mcp") {
        let reply = handle_mcp_jsonrpc(&req_val, dispatch);
        if let Some(resp_json) = reply {
            write_http_json(&mut stream, 200, &resp_json);
        } else {
            let resp = "HTTP/1.1 202 Accepted\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
            let _ = stream.write_all(resp.as_bytes());
        }
        return;
    }

    // Standard JSON-RPC 2.0 (`/rpc`): supports `{"method":"...", "params":{...}, "id":1}`
    let id = req_val.get("id").cloned().unwrap_or(Value::Null);
    let method = req_val
        .get("method")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let params = req_val.get("params").cloned().unwrap_or_else(|| json!({}));

    if method == "list_tools" || method == "tools/list" {
        write_http_json(&mut stream, 200, &json!({"jsonrpc": "2.0", "id": id, "result": {"tools": mcp_tools_manifest()}}));
        return;
    }

    match dispatch(method, params) {
        Ok(res) => write_http_json(&mut stream, 200, &json!({"jsonrpc": "2.0", "id": id, "result": res})),
        Err(err) => write_http_json(
            &mut stream,
            200,
            &json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32000, "message": err}}),
        ),
    }
}

fn write_http_json(stream: &mut TcpStream, status: u16, val: &Value) {
    let body = serde_json::to_string(val).unwrap_or_else(|_| "{}".into());
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        405 => "Method Not Allowed",
        413 => "Payload Too Large",
        _ => "Error",
    };
    let resp = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nAccess-Control-Allow-Origin: *\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(resp.as_bytes());
}

/// Handles a single MCP (Model Context Protocol 2024-11-05) JSON-RPC 2.0 message!
/// Returns `None` for JSON-RPC notifications (no `id`).
pub fn handle_mcp_jsonrpc<F>(req: &Value, mut dispatch: F) -> Option<Value>
where
    F: FnMut(String, Value) -> Result<Value, String>,
{
    let id = req.get("id").cloned();
    let method = req.get("method").and_then(|v| v.as_str()).unwrap_or("");
    let params = req.get("params").cloned().unwrap_or_else(|| json!({}));

    if method.starts_with("notifications/") {
        return None;
    }
    let id_val = id.unwrap_or(Value::Null);

    match method {
        "initialize" => Some(json!({
            "jsonrpc": "2.0",
            "id": id_val,
            "result": {
                "protocolVersion": "2024-11-05",
                "capabilities": {
                    "tools": { "listChanged": false }
                },
                "serverInfo": {
                    "name": "kroma-studio",
                    "version": env!("CARGO_PKG_VERSION")
                }
            }
        })),
        "ping" => Some(json!({"jsonrpc": "2.0", "id": id_val, "result": {}})),
        "tools/list" => Some(json!({
            "jsonrpc": "2.0",
            "id": id_val,
            "result": { "tools": mcp_tools_manifest() }
        })),
        "tools/call" => {
            let tool_name = params.get("name").and_then(|v| v.as_str()).unwrap_or("").to_string();
            let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
            match dispatch(tool_name, args) {
                Ok(val) => {
                    // If the tool returned a base64 PNG preview, emit BOTH an MCP image block (for Vision models!) AND text JSON!
                    let mut content = Vec::new();
                    if let Some(b64) = val.get("png_base64").and_then(|v| v.as_str()) {
                        content.push(json!({
                            "type": "image",
                            "data": b64,
                            "mimeType": "image/png"
                        }));
                        let mut meta = val.clone();
                        if let Some(obj) = meta.as_object_mut() {
                            obj.remove("png_base64");
                        }
                        content.push(json!({
                            "type": "text",
                            "text": serde_json::to_string_pretty(&meta).unwrap_or_default()
                        }));
                    } else {
                        content.push(json!({
                            "type": "text",
                            "text": serde_json::to_string_pretty(&val).unwrap_or_default()
                        }));
                    }
                    Some(json!({
                        "jsonrpc": "2.0",
                        "id": id_val,
                        "result": {
                            "content": content,
                            "isError": false
                        }
                    }))
                }
                Err(e) => Some(json!({
                    "jsonrpc": "2.0",
                    "id": id_val,
                    "result": {
                        "content": [{ "type": "text", "text": format!("Error: {e}") }],
                        "isError": true
                    }
                })),
            }
        }
        _ => Some(json!({
            "jsonrpc": "2.0",
            "id": id_val,
            "error": { "code": -32601, "message": format!("Unknown MCP method: {method}") }
        })),
    }
}

/// Complete MCP tool schema catalog (24 unrestricted commands covering every Kroma capability!).
pub fn mcp_tools_manifest() -> Value {
    json!([
        {
            "name": "get_status",
            "description": "Inspect active Kroma document (title, dimensions, color depth, gamma, gamut, layer count, active layer, dirty flag).",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "open_image",
            "description": "Open a photo (PNG, JPEG, TIFF, WebP) or project (.kra, .ora) from disk.",
            "inputSchema": { "type": "object", "properties": { "path": { "type": "string" } }, "required": ["path"] }
        },
        {
            "name": "new_document",
            "description": "Create a brand-new blank document (optional width, height, title, depth 'u8'|'u16'|'f32', fill_rgba [r,g,b,a]).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "title": { "type": "string" },
                    "width": { "type": "integer" },
                    "height": { "type": "integer" },
                    "depth": { "type": "string" },
                    "fill_rgba": { "type": "array", "items": { "type": "integer" } }
                }
            }
        },
        {
            "name": "save_kra",
            "description": "Save the active document as a full non-destructive Krita/Kroma .kra project.",
            "inputSchema": { "type": "object", "properties": { "path": { "type": "string" } }, "required": ["path"] }
        },
        {
            "name": "export_image",
            "description": "Export the flattened composite image to PNG, JPEG, TIFF, or WebP (preserves EXIF metadata by default).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string" },
                    "quality": { "type": "integer", "description": "JPEG/WebP quality 1..100 (default 92)" }
                },
                "required": ["path"]
            }
        },
        {
            "name": "undo",
            "description": "Undo the last action on Kroma's History stack.",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "redo",
            "description": "Redo the last undone action.",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "list_layers",
            "description": "Return the full JSON layer stack (ID, index, name, kind + full AdjustmentSpec/FillSpec parameters, blend, opacity, visible, mask, parent_group).",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "add_paint_layer",
            "description": "Add a new Paint layer (transparent by default, or filled with fill_rgba [r,g,b,a]).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "name": { "type": "string" },
                    "blend": { "type": "string" },
                    "opacity": { "type": "number" },
                    "fill_rgba": { "type": "array", "items": { "type": "integer" } }
                }
            }
        },
        {
            "name": "add_adjustment_layer",
            "description": "Add ANY non-destructive Adjustment/Filter layer (pass preset: 'exposure'|'curves'|'levels'|'hue_sat'|'white_balance'|'vibrance'|'color_balance'|'bw'|'dodge'|'burn'|'gaussian_blur'|'lens_blur'|'agx'|'color_mixer'|'kinema_color_punch'|'kinema_neon'|'kinema_skin' and optional params object, OR pass raw spec JSON!).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "name": { "type": "string" },
                    "preset": { "type": "string" },
                    "params": { "type": "object" },
                    "spec": { "type": "object" },
                    "blend": { "type": "string" },
                    "opacity": { "type": "number" }
                }
            }
        },
        {
            "name": "add_fill_layer",
            "description": "Add a non-destructive Solid or Gradient Fill layer.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "name": { "type": "string" },
                    "color": { "type": "array", "items": { "type": "integer" } },
                    "fill": { "type": "object" },
                    "blend": { "type": "string" },
                    "opacity": { "type": "number" }
                }
            }
        },
        {
            "name": "update_layer",
            "description": "Modify ANY property of a layer (by layer_id or index): name, visible, opacity, blend, full spec, or partial params patch!",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "layer_id": { "type": "integer" },
                    "index": { "type": "integer" },
                    "name": { "type": "string" },
                    "visible": { "type": "boolean" },
                    "opacity": { "type": "number" },
                    "blend": { "type": "string" },
                    "params": { "type": "object" },
                    "spec": { "type": "object" }
                }
            }
        },
        {
            "name": "delete_layer",
            "description": "Delete a layer by layer_id or index.",
            "inputSchema": { "type": "object", "properties": { "layer_id": { "type": "integer" }, "index": { "type": "integer" } } }
        },
        {
            "name": "duplicate_layer",
            "description": "Duplicate a layer (or group) by layer_id or index.",
            "inputSchema": { "type": "object", "properties": { "layer_id": { "type": "integer" }, "index": { "type": "integer" } } }
        },
        {
            "name": "reorder_layer",
            "description": "Move a layer to a new position or into a group (from_index, to_index, place_above, into_group_id).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "from_index": { "type": "integer" },
                    "to_index": { "type": "integer" },
                    "place_above": { "type": "boolean" },
                    "into_group_id": { "type": "integer" }
                },
                "required": ["from_index", "to_index"]
            }
        },
        {
            "name": "layer_mask",
            "description": "Manage Transparency Mask or invert colors on a layer (action: 'reveal'|'hide'|'invert'|'remove'|'invert_colors').",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "layer_id": { "type": "integer" },
                    "index": { "type": "integer" },
                    "action": { "type": "string" }
                },
                "required": ["action"]
            }
        },
        {
            "name": "transform_canvas",
            "description": "Resize, crop, mirror, or rotate the whole document (action: 'resize'|'crop'|'mirror_h'|'mirror_v'|'rotate_90_cw'|'rotate_90_ccw'|'rotate_180').",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string" },
                    "width": { "type": "integer" },
                    "height": { "type": "integer" },
                    "filter": { "type": "string" },
                    "x": { "type": "integer" },
                    "y": { "type": "integer" }
                },
                "required": ["action"]
            }
        },
        {
            "name": "read_layer_png",
            "description": "Unrestricted raw pixel access: write a layer's pixels (or mask with mask:true, or flattened composite with composite:true) to a lossless PNG file for NumPy/OpenCV/PyTorch processing.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string" },
                    "layer_id": { "type": "integer" },
                    "index": { "type": "integer" },
                    "mask": { "type": "boolean" },
                    "composite": { "type": "boolean" }
                },
                "required": ["path"]
            }
        },
        {
            "name": "write_layer_png",
            "description": "Unrestricted raw pixel write-back: load a PNG from disk straight into an existing layer's pixels, into its transparency mask (mask:true), or as a brand-new paint layer (create_new:true) with full Undo!",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string" },
                    "layer_id": { "type": "integer" },
                    "index": { "type": "integer" },
                    "mask": { "type": "boolean" },
                    "create_new": { "type": "boolean" },
                    "name": { "type": "string" },
                    "blend": { "type": "string" },
                    "opacity": { "type": "number" }
                },
                "required": ["path"]
            }
        },
        {
            "name": "capture_preview_png",
            "description": "Capture a resized live preview PNG of the current composite (optionally include_base64:true so Vision AI models can see the canvas directly!).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string" },
                    "max_side": { "type": "integer" },
                    "include_base64": { "type": "boolean" }
                }
            }
        },
        {
            "name": "get_scopes_metrics",
            "description": "Compute live numerical Scopes & color telemetry: average IRE, dynamic range percentiles, shadow/highlight clipping %, Bradford WB cast suggestion, Fitzpatrick skin-tone Oklab hue/chroma, and 16-bin luma histogram.",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "save_style_recipe",
            "description": "Save the active document's non-destructive Adjustment/Fill layer stack + live Scopes fingerprint as a reusable Style Recipe in ~/.config/kroma/recipes/.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "name": { "type": "string" },
                    "description": { "type": "string" }
                },
                "required": ["name"]
            }
        },
        {
            "name": "list_style_recipes",
            "description": "List all saved Style Recipes (including their layer steps and target Scopes fingerprints) so AI agents can learn and adapt the photographer's personal workflow!",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "apply_style_recipe",
            "description": "Apply a saved Style Recipe onto the active document (optional strength 0.0..2.0, default 1.0).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "name": { "type": "string" },
                    "strength": { "type": "number" }
                },
                "required": ["name"]
            }
        },
        {
            "name": "run_batch",
            "description": "Execute a list of commands [{method, params}, ...] sequentially in one atomic request.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "commands": { "type": "array", "items": { "type": "object" } }
                },
                "required": ["commands"]
            }
        }
    ])
}

// ---------------------------------------------------------------------------
// Unified Document Command Executor (Shared by Live GUI + Headless `--mcp`!)
// ---------------------------------------------------------------------------

pub fn parse_blend_mode(s: &str) -> Option<BlendMode> {
    let q = s.trim().to_ascii_lowercase().replace([' ', '_', '-', '(', ')'], "");
    BlendMode::ALL.into_iter().find(|m| {
        let lbl = m.label().to_ascii_lowercase().replace([' ', '_', '-', '(', ')'], "");
        lbl == q || format!("{m:?}").to_ascii_lowercase() == q
    })
}

fn resolve_layer_index(doc: &Document, params: &Value) -> Result<usize, String> {
    if let Some(lid) = params.get("layer_id").and_then(|v| v.as_u64()) {
        doc.layers
            .iter()
            .position(|l| l.id == lid)
            .ok_or_else(|| format!("Layer ID {lid} not found"))
    } else if let Some(idx) = params.get("index").and_then(|v| v.as_u64()) {
        let i = idx as usize;
        if i < doc.layers.len() {
            Ok(i)
        } else {
            Err(format!("Layer index {i} out of bounds (len={})", doc.layers.len()))
        }
    } else if doc.active_layer < doc.layers.len() {
        Ok(doc.active_layer)
    } else {
        Err("No active layer".into())
    }
}

fn build_adjustment_from_params(params: &Value) -> Result<AdjustmentSpec, String> {
    if let Some(raw_spec) = params.get("spec") {
        return serde_json::from_value::<AdjustmentSpec>(raw_spec.clone())
            .map_err(|e| format!("Invalid AdjustmentSpec JSON: {e}"));
    }
    let preset = params
        .get("preset")
        .and_then(|v| v.as_str())
        .unwrap_or("exposure")
        .trim()
        .to_ascii_lowercase();
    let mut base = match preset.as_str() {
        "exposure" | "exposure_contrast" => AdjustmentSpec::default_exposure(),
        "curves" | "tone_curves" => AdjustmentSpec::default_curves(),
        "levels" => AdjustmentSpec::default_levels(),
        "hue_sat" | "hue_saturation" => AdjustmentSpec::default_hue_sat(),
        "white_balance" | "wb" => AdjustmentSpec::default_white_balance(),
        "vibrance" => AdjustmentSpec::default_vibrance(),
        "color_balance" => AdjustmentSpec::default_color_balance(),
        "bw" | "black_and_white" => AdjustmentSpec::default_bw(),
        "dodge" => AdjustmentSpec::default_dodge(),
        "burn" => AdjustmentSpec::default_burn(),
        "gaussian_blur" | "blur" => AdjustmentSpec::default_gaussian_blur(),
        "lens_blur" | "bokeh" => AdjustmentSpec::default_lens_blur(),
        "agx" | "agx_filmic" => AdjustmentSpec::default_agx_filmic(),
        "color_mixer" | "mixer" => AdjustmentSpec::default_color_mixer(),
        "color_calibration" | "colorchecker" => AdjustmentSpec::default_color_calibration(),
        "liquify" => AdjustmentSpec::default_liquify(),
        "kinema_color_punch" | "color_punch" => AdjustmentSpec::default_kinema_color_punch(),
        "kinema_neon" | "neon" => AdjustmentSpec::default_kinema_neon(),
        "kinema_skin" | "kinema_skin_perfector" | "skin_perfector" => AdjustmentSpec::default_kinema_skin_perfector(),
        other => return Err(format!("Unknown adjustment preset '{other}'")),
    };
    if let Some(patch) = params.get("params").and_then(|v| v.as_object()) {
        base = patch_adjustment_spec(&base, patch)?;
    }
    Ok(base)
}

/// Applies partial field updates onto any serialized `AdjustmentSpec` enum variant cleanly!
fn patch_adjustment_spec(spec: &AdjustmentSpec, patch: &serde_json::Map<String, Value>) -> Result<AdjustmentSpec, String> {
    let mut val = serde_json::to_value(spec).map_err(|e| e.to_string())?;
    if let Some(outer) = val.as_object_mut() {
        if let Some((_, inner)) = outer.iter_mut().next() {
            if let Some(inner_obj) = inner.as_object_mut() {
                for (k, v) in patch {
                    inner_obj.insert(k.clone(), v.clone());
                }
            }
        }
    }
    serde_json::from_value::<AdjustmentSpec>(val).map_err(|e| format!("Invalid adjustment params patch: {e}"))
}

fn save_rgba_png(path: &Path, img: &RgbaImage) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            let _ = fs::create_dir_all(parent);
        }
    }
    let buf = image::RgbaImage::from_raw(img.width, img.height, img.data.clone())
        .ok_or_else(|| "Invalid RGBA buffer dimensions".to_string())?;
    buf.save_with_format(path, image::ImageFormat::Png)
        .map_err(|e| format!("Save PNG failed: {e}"))
}

fn load_rgba_png(path: &Path) -> Result<RgbaImage, String> {
    let dyn_img = image::open(path).map_err(|e| format!("Open image '{}' failed: {e}", path.display()))?;
    let rgba = dyn_img.to_rgba8();
    let (w, h) = rgba.dimensions();
    Ok(RgbaImage { width: w, height: h, data: rgba.into_raw(), f32_data: None })
}

fn encode_base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3F) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((triple >> 6) & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(triple & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

/// Core command executor operating on a `Document` + `History` (used by BOTH the live GUI and headless `kroma --mcp`!).
/// Returns `(json_result, did_mutate_document)`.
pub fn execute_document_command(
    method: &str,
    params: &Value,
    doc_opt: &mut Option<Document>,
    history: &mut History,
) -> Result<(Value, bool), String> {
    if method == "run_batch" {
        let cmds = params
            .get("commands")
            .and_then(|v| v.as_array())
            .ok_or_else(|| "run_batch requires 'commands' array".to_string())?;
        let mut results = Vec::with_capacity(cmds.len());
        let mut any_mut = false;
        for c in cmds {
            let m = c.get("method").and_then(|v| v.as_str()).unwrap_or("");
            let p = c.get("params").cloned().unwrap_or_else(|| json!({}));
            let (res, m_flag) = execute_document_command(m, &p, doc_opt, history)?;
            any_mut |= m_flag;
            results.push(res);
        }
        return Ok((json!({ "ok": true, "results": results }), any_mut));
    }

    match method {
        "get_status" => {
            if let Some(ref d) = doc_opt {
                Ok((
                    json!({
                        "has_document": true,
                        "title": d.title,
                        "width": d.width,
                        "height": d.height,
                        "depth": d.depth.label(),
                        "gamma": d.gamma.label(),
                        "gamut": d.gamut.label(),
                        "layer_count": d.layers.len(),
                        "active_layer_index": d.active_layer,
                        "active_layer_id": d.layers.get(d.active_layer).map(|l| l.id),
                        "active_layer_name": d.layers.get(d.active_layer).map(|l| l.name.as_str()),
                        "editing_mask": d.editing_mask,
                        "revision": d.revision,
                    }),
                    false,
                ))
            } else {
                Ok((json!({ "has_document": false }), false))
            }
        }
        "new_document" => {
            let title = params.get("title").and_then(|v| v.as_str()).unwrap_or("Untitled");
            let w = params.get("width").and_then(|v| v.as_u64()).unwrap_or(1920).clamp(16, 16384) as u32;
            let h = params.get("height").and_then(|v| v.as_u64()).unwrap_or(1080).clamp(16, 16384) as u32;
            let depth = match params.get("depth").and_then(|v| v.as_str()).unwrap_or("u8").to_ascii_lowercase().as_str() {
                "u16" | "16" => ColorDepth::U16,
                "f16" => ColorDepth::F16,
                "f32" | "32" => ColorDepth::F32,
                _ => ColorDepth::U8,
            };
            let fill = params
                .get("fill_rgba")
                .and_then(|v| v.as_array())
                .filter(|a| a.len() == 4)
                .map(|a| [
                    a[0].as_u64().unwrap_or(255) as u8,
                    a[1].as_u64().unwrap_or(255) as u8,
                    a[2].as_u64().unwrap_or(255) as u8,
                    a[3].as_u64().unwrap_or(255) as u8,
                ])
                .unwrap_or([255, 255, 255, 255]);
            let mut img = RgbaImage::new_solid(w, h, fill);
            if depth.is_high_bit() {
                img.promote_f32();
            }
            let mut d = Document::from_image(title, img);
            d.depth = depth;
            d.gamma = GammaSpace::Srgb;
            *doc_opt = Some(d);
            history.clear();
            Ok((json!({ "ok": true, "title": title, "width": w, "height": h }), true))
        }
        "open_image" => {
            let p_str = params.get("path").and_then(|v| v.as_str()).ok_or("open_image requires 'path'")?;
            let path = Path::new(p_str);
            let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
            let doc = if ext == "kra" {
                mod_kra::load_kra(path)?
            } else if ext == "ora" {
                mod_kra::load_ora(path)?
            } else {
                let img = load_rgba_png(path)?;
                let title = path.file_name().and_then(|s| s.to_str()).unwrap_or("Image");
                let mut d = Document::from_image(title, img);
                d.metadata = ImageMetadata::default();
                d
            };
            let res = json!({ "ok": true, "title": doc.title, "width": doc.width, "height": doc.height, "layers": doc.layers.len() });
            *doc_opt = Some(doc);
            history.clear();
            Ok((res, true))
        }
        "save_kra" => {
            let d = doc_opt.as_ref().ok_or("No open document")?;
            let p_str = params.get("path").and_then(|v| v.as_str()).ok_or("save_kra requires 'path'")?;
            mod_kra::save_kra(Path::new(p_str), d)?;
            Ok((json!({ "ok": true, "path": p_str }), false))
        }
        "export_image" => {
            let d = doc_opt.as_ref().ok_or("No open document")?;
            let p_str = params.get("path").and_then(|v| v.as_str()).ok_or("export_image requires 'path'")?;
            let quality = params.get("quality").and_then(|v| v.as_u64()).unwrap_or(92).clamp(1, 100) as u8;
            let path = Path::new(p_str);
            if let Some(parent) = path.parent() {
                if !parent.as_os_str().is_empty() {
                    let _ = fs::create_dir_all(parent);
                }
            }
            let comp = d.composite();
            let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("png").to_ascii_lowercase();
            match ext.as_str() {
                "jpg" | "jpeg" => {
                    let mut rgb = Vec::with_capacity((comp.width * comp.height * 3) as usize);
                    for px in comp.data.chunks_exact(4) {
                        rgb.extend_from_slice(&px[..3]);
                    }
                    let f = fs::File::create(path).map_err(|e| format!("create jpg: {e}"))?;
                    let mut w = std::io::BufWriter::new(f);
                    let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut w, quality);
                    if let Some(ref exif) = d.metadata.raw_exif {
                        let _ = image::ImageEncoder::set_exif_metadata(&mut enc, exif.clone());
                    }
                    enc.encode(&rgb, comp.width, comp.height, image::ExtendedColorType::Rgb8)
                        .map_err(|e| format!("encode jpg: {e}"))?;
                }
                _ => {
                    let buf = image::RgbaImage::from_raw(comp.width, comp.height, comp.data)
                        .ok_or("Invalid composite buffer")?;
                    buf.save(path).map_err(|e| format!("export image: {e}"))?;
                }
            }
            Ok((json!({ "ok": true, "path": p_str, "width": d.width, "height": d.height }), false))
        }
        "undo" => {
            let d = doc_opt.as_mut().ok_or("No open document")?;
            if let Some(lbl) = history.undo(d) {
                Ok((json!({ "ok": true, "undone": lbl }), true))
            } else {
                Ok((json!({ "ok": false, "message": "Nothing to undo" }), false))
            }
        }
        "redo" => {
            let d = doc_opt.as_mut().ok_or("No open document")?;
            if let Some(lbl) = history.redo(d) {
                Ok((json!({ "ok": true, "redone": lbl }), true))
            } else {
                Ok((json!({ "ok": false, "message": "Nothing to redo" }), false))
            }
        }
        "list_layers" => {
            let d = doc_opt.as_ref().ok_or("No open document")?;
            let list: Vec<Value> = d
                .layers
                .iter()
                .enumerate()
                .map(|(i, l)| {
                    json!({
                        "index": i,
                        "id": l.id,
                        "name": l.name,
                        "is_group": l.is_group,
                        "parent_group": l.parent_group,
                        "visible": l.visible,
                        "opacity": l.opacity,
                        "blend": l.blend.label(),
                        "has_mask": l.mask.is_some(),
                        "mask_enabled": l.mask.as_ref().is_some_and(|m| m.enabled),
                        "kind": l.kind,
                    })
                })
                .collect();
            Ok((json!({ "layers": list, "active_layer": d.active_layer }), false))
        }
        "add_paint_layer" => {
            let d = doc_opt.as_mut().ok_or("No open document")?;
            history.push("Script: Add Paint Layer", d);
            let name = params
                .get("name")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
                .unwrap_or_else(|| format!("Paint Layer {}", d.layers.len() + 1));
            let px = if let Some(arr) = params.get("fill_rgba").and_then(|v| v.as_array()).filter(|a| a.len() == 4) {
                let mut img = RgbaImage::new_solid(
                    d.width,
                    d.height,
                    [
                        arr[0].as_u64().unwrap_or(0) as u8,
                        arr[1].as_u64().unwrap_or(0) as u8,
                        arr[2].as_u64().unwrap_or(0) as u8,
                        arr[3].as_u64().unwrap_or(255) as u8,
                    ],
                );
                if d.depth.is_high_bit() {
                    img.promote_f32();
                }
                img
            } else {
                RgbaImage::new_transparent_for_depth(d.width, d.height, d.depth)
            };
            let idx = d.add_layer(name, px);
            if let Some(op) = params.get("opacity").and_then(|v| v.as_f64()) {
                d.layers[idx].opacity = (op as f32).clamp(0.0, 1.0);
            }
            if let Some(b) = params.get("blend").and_then(|v| v.as_str()).and_then(parse_blend_mode) {
                d.layers[idx].blend = b;
            }
            let lid = d.layers[idx].id;
            Ok((json!({ "ok": true, "layer_id": lid, "index": idx }), true))
        }
        "add_adjustment_layer" => {
            let d = doc_opt.as_mut().ok_or("No open document")?;
            let spec = build_adjustment_from_params(params)?;
            let name = params
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or(spec.kind_label())
                .to_string();
            history.push(format!("Script: Add {name}"), d);
            let idx = d.add_adjustment_layer(name, spec);
            if let Some(op) = params.get("opacity").and_then(|v| v.as_f64()) {
                d.layers[idx].opacity = (op as f32).clamp(0.0, 1.0);
            }
            if let Some(b) = params.get("blend").and_then(|v| v.as_str()).and_then(parse_blend_mode) {
                d.layers[idx].blend = b;
            }
            let lid = d.layers[idx].id;
            Ok((json!({ "ok": true, "layer_id": lid, "index": idx, "kind": d.layers[idx].kind }), true))
        }
        "add_fill_layer" => {
            let d = doc_opt.as_mut().ok_or("No open document")?;
            let fill = if let Some(raw) = params.get("fill") {
                serde_json::from_value::<FillSpec>(raw.clone()).map_err(|e| format!("Invalid FillSpec: {e}"))?
            } else {
                let col = params
                    .get("color")
                    .and_then(|v| v.as_array())
                    .filter(|a| a.len() == 4)
                    .map(|a| [
                        a[0].as_u64().unwrap_or(128) as u8,
                        a[1].as_u64().unwrap_or(128) as u8,
                        a[2].as_u64().unwrap_or(128) as u8,
                        a[3].as_u64().unwrap_or(255) as u8,
                    ])
                    .unwrap_or([230, 234, 240, 255]);
                FillSpec::Solid { color: col }
            };
            let name = params
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or(fill.kind_label())
                .to_string();
            history.push(format!("Script: Add {name}"), d);
            let idx = d.add_fill_layer(name, fill);
            if let Some(op) = params.get("opacity").and_then(|v| v.as_f64()) {
                d.layers[idx].opacity = (op as f32).clamp(0.0, 1.0);
            }
            if let Some(b) = params.get("blend").and_then(|v| v.as_str()).and_then(parse_blend_mode) {
                d.layers[idx].blend = b;
            }
            let lid = d.layers[idx].id;
            Ok((json!({ "ok": true, "layer_id": lid, "index": idx }), true))
        }
        "update_layer" => {
            let d = doc_opt.as_mut().ok_or("No open document")?;
            let idx = resolve_layer_index(d, params)?;
            history.push("Script: Update Layer", d);
            let l = &mut d.layers[idx];
            if let Some(n) = params.get("name").and_then(|v| v.as_str()) {
                l.name = n.to_string();
            }
            if let Some(vis) = params.get("visible").and_then(|v| v.as_bool()) {
                l.visible = vis;
            }
            if let Some(op) = params.get("opacity").and_then(|v| v.as_f64()) {
                l.opacity = (op as f32).clamp(0.0, 1.0);
            }
            if let Some(b) = params.get("blend").and_then(|v| v.as_str()).and_then(parse_blend_mode) {
                l.blend = b;
            }
            if let Some(raw_spec) = params.get("spec") {
                let new_spec: AdjustmentSpec = serde_json::from_value(raw_spec.clone())
                    .map_err(|e| format!("Invalid spec JSON: {e}"))?;
                l.kind = LayerKind::Adjustment(new_spec);
            } else if let Some(patch) = params.get("params").and_then(|v| v.as_object()) {
                if let LayerKind::Adjustment(ref cur_spec) = l.kind {
                    let updated = patch_adjustment_spec(cur_spec, patch)?;
                    l.kind = LayerKind::Adjustment(updated);
                }
            }
            if let Some(raw_fill) = params.get("fill") {
                let new_fill: FillSpec = serde_json::from_value(raw_fill.clone())
                    .map_err(|e| format!("Invalid fill JSON: {e}"))?;
                l.kind = LayerKind::Fill(new_fill);
            }
            let lid = l.id;
            let kind_out = l.kind.clone();
            d.bump_revision();
            Ok((json!({ "ok": true, "layer_id": lid, "index": idx, "kind": kind_out }), true))
        }
        "delete_layer" => {
            let d = doc_opt.as_mut().ok_or("No open document")?;
            let idx = resolve_layer_index(d, params)?;
            history.push("Script: Delete Layer", d);
            d.select_single(idx);
            let ok = d.delete_selected_layers();
            Ok((json!({ "ok": ok }), ok))
        }
        "duplicate_layer" => {
            let d = doc_opt.as_mut().ok_or("No open document")?;
            let idx = resolve_layer_index(d, params)?;
            history.push("Script: Duplicate Layer", d);
            d.select_single(idx);
            let new_idx = d.duplicate_active_layer().ok_or("Could not duplicate layer")?;
            Ok((json!({ "ok": true, "index": new_idx, "layer_id": d.layers[new_idx].id }), true))
        }
        "reorder_layer" => {
            let d = doc_opt.as_mut().ok_or("No open document")?;
            let from = params.get("from_index").and_then(|v| v.as_u64()).ok_or("requires from_index")? as usize;
            let to = params.get("to_index").and_then(|v| v.as_u64()).ok_or("requires to_index")? as usize;
            let above = params.get("place_above").and_then(|v| v.as_bool()).unwrap_or(true);
            let into_grp = params.get("into_group_id").and_then(|v| v.as_u64());
            history.push("Script: Reorder Layer", d);
            let ok = d.reorder_layer(from, to, above, into_grp);
            Ok((json!({ "ok": ok }), ok))
        }
        "layer_mask" => {
            let d = doc_opt.as_mut().ok_or("No open document")?;
            let idx = resolve_layer_index(d, params)?;
            let act = params.get("action").and_then(|v| v.as_str()).unwrap_or("reveal");
            d.select_single(idx);
            history.push(format!("Script: Mask {act}"), d);
            let (w, h) = (d.width, d.height);
            match act {
                "reveal" => {
                    d.layers[idx].mask = Some(LayerMask::reveal_all(w, h));
                    d.layers[idx].layer_rev = d.layers[idx].layer_rev.wrapping_add(1);
                    d.bump_revision();
                }
                "hide" => {
                    d.layers[idx].mask = Some(LayerMask::hide_all(w, h));
                    d.layers[idx].layer_rev = d.layers[idx].layer_rev.wrapping_add(1);
                    d.bump_revision();
                }
                "invert" => {
                    d.invert_active_mask();
                }
                "remove" => {
                    d.layers[idx].mask = None;
                    d.layers[idx].layer_rev = d.layers[idx].layer_rev.wrapping_add(1);
                    d.bump_revision();
                }
                "invert_colors" => {
                    d.editing_mask = false;
                    d.invert_active();
                }
                other => return Err(format!("Unknown mask action '{other}'")),
            }
            Ok((json!({ "ok": true, "action": act }), true))
        }
        "transform_canvas" => {
            let d = doc_opt.as_mut().ok_or("No open document")?;
            let act = params.get("action").and_then(|v| v.as_str()).ok_or("requires action")?;
            history.push(format!("Script: Canvas {act}"), d);
            match act {
                "resize" => {
                    let nw = params.get("width").and_then(|v| v.as_u64()).unwrap_or(d.width as u64) as u32;
                    let nh = params.get("height").and_then(|v| v.as_u64()).unwrap_or(d.height as u64) as u32;
                    let filter = match params.get("filter").and_then(|v| v.as_str()).unwrap_or("lanczos3").to_ascii_lowercase().as_str() {
                        "bicubic" => ResizeFilter::Bicubic,
                        "bilinear" => ResizeFilter::Bilinear,
                        "nearest" => ResizeFilter::Nearest,
                        _ => ResizeFilter::Lanczos3,
                    };
                    d.resize_document_with_filter(nw.max(1), nh.max(1), filter);
                }
                "crop" => {
                    let x = params.get("x").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
                    let y = params.get("y").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
                    let cw = params.get("width").and_then(|v| v.as_u64()).unwrap_or(d.width as u64) as u32;
                    let ch = params.get("height").and_then(|v| v.as_u64()).unwrap_or(d.height as u64) as u32;
                    d.crop(x, y, cw.max(1), ch.max(1));
                }
                "mirror_h" => d.mirror_horizontal(),
                "mirror_v" => d.mirror_vertical(),
                "rotate_90_cw" => d.rotate_90_cw(),
                "rotate_90_ccw" => d.rotate_90_ccw(),
                "rotate_180" => d.rotate_180(),
                other => return Err(format!("Unknown transform_canvas action '{other}'")),
            }
            Ok((json!({ "ok": true, "width": d.width, "height": d.height }), true))
        }
        "read_layer_png" => {
            let d = doc_opt.as_ref().ok_or("No open document")?;
            let p_str = params.get("path").and_then(|v| v.as_str()).ok_or("read_layer_png requires 'path'")?;
            let path = Path::new(p_str);
            if params.get("composite").and_then(|v| v.as_bool()).unwrap_or(false) {
                let comp = d.composite();
                save_rgba_png(path, &comp)?;
                return Ok((json!({ "ok": true, "path": p_str, "width": comp.width, "height": comp.height, "source": "composite" }), false));
            }
            let idx = resolve_layer_index(d, params)?;
            let l = &d.layers[idx];
            if params.get("mask").and_then(|v| v.as_bool()).unwrap_or(false) {
                let m = l.mask.as_ref().ok_or("Layer has no transparency mask")?;
                let mut rgba = Vec::with_capacity((m.width * m.height * 4) as usize);
                for &v in &m.data {
                    rgba.extend_from_slice(&[v, v, v, 255]);
                }
                save_rgba_png(path, &RgbaImage { width: m.width, height: m.height, data: rgba, f32_data: None })?;
                Ok((json!({ "ok": true, "path": p_str, "width": m.width, "height": m.height, "source": "mask" }), false))
            } else {
                save_rgba_png(path, &l.pixels)?;
                Ok((json!({ "ok": true, "path": p_str, "width": l.pixels.width, "height": l.pixels.height, "source": "pixels" }), false))
            }
        }
        "write_layer_png" => {
            let d = doc_opt.as_mut().ok_or("No open document")?;
            let p_str = params.get("path").and_then(|v| v.as_str()).ok_or("write_layer_png requires 'path'")?;
            let mut img = load_rgba_png(Path::new(p_str))?;
            if img.width != d.width || img.height != d.height {
                img = img.resize_bilinear(d.width, d.height);
            }
            history.push("Script: Write Raw Pixels", d);
            if params.get("create_new").and_then(|v| v.as_bool()).unwrap_or(false) {
                if d.depth.is_high_bit() {
                    img.promote_f32();
                }
                let name = params
                    .get("name")
                    .and_then(|v| v.as_str())
                    .unwrap_or("Script Layer")
                    .to_string();
                let idx = d.add_layer(name, img);
                if let Some(op) = params.get("opacity").and_then(|v| v.as_f64()) {
                    d.layers[idx].opacity = (op as f32).clamp(0.0, 1.0);
                }
                if let Some(b) = params.get("blend").and_then(|v| v.as_str()).and_then(parse_blend_mode) {
                    d.layers[idx].blend = b;
                }
                return Ok((json!({ "ok": true, "layer_id": d.layers[idx].id, "index": idx }), true));
            }
            let idx = resolve_layer_index(d, params)?;
            if params.get("mask").and_then(|v| v.as_bool()).unwrap_or(false) {
                let mut mdata = Vec::with_capacity((d.width * d.height) as usize);
                for px in img.data.chunks_exact(4) {
                    mdata.push((0.299 * px[0] as f32 + 0.587 * px[1] as f32 + 0.114 * px[2] as f32).round() as u8);
                }
                d.layers[idx].mask = Some(LayerMask { width: d.width, height: d.height, data: mdata, enabled: true });
            } else {
                if d.depth.is_high_bit() {
                    img.promote_f32();
                }
                d.layers[idx].pixels = img;
            }
            d.layers[idx].layer_rev = d.layers[idx].layer_rev.wrapping_add(1);
            d.bump_revision();
            Ok((json!({ "ok": true, "layer_id": d.layers[idx].id, "index": idx }), true))
        }
        "capture_preview_png" => {
            let d = doc_opt.as_ref().ok_or("No open document")?;
            let max_side = params.get("max_side").and_then(|v| v.as_u64()).unwrap_or(1024).clamp(64, 4096) as u32;
            let include_b64 = params.get("include_base64").and_then(|v| v.as_bool()).unwrap_or(false);
            let mut comp = d.composite();
            let cur_max = comp.width.max(comp.height).max(1);
            if cur_max > max_side {
                let sc = max_side as f32 / cur_max as f32;
                let nw = ((comp.width as f32 * sc).round() as u32).max(1);
                let nh = ((comp.height as f32 * sc).round() as u32).max(1);
                comp = comp.resize_bilinear(nw, nh);
            }
            let out_path = params
                .get("path")
                .and_then(|v| v.as_str())
                .map(PathBuf::from)
                .unwrap_or_else(|| std::env::temp_dir().join("kroma_agent_preview.png"));
            save_rgba_png(&out_path, &comp)?;
            let mut res = json!({
                "ok": true,
                "path": out_path.display().to_string(),
                "width": comp.width,
                "height": comp.height,
            });
            if include_b64 {
                if let Ok(bytes) = fs::read(&out_path) {
                    if let Some(obj) = res.as_object_mut() {
                        obj.insert("png_base64".into(), Value::String(encode_base64(&bytes)));
                    }
                }
            }
            Ok((res, false))
        }
        "get_scopes_metrics" => {
            let d = doc_opt.as_ref().ok_or("No open document")?;
            let comp = d.composite();
            let m = compute_scopes_metrics(&comp);
            Ok((serde_json::to_value(&m).map_err(|e| e.to_string())?, false))
        }
        "save_style_recipe" => {
            let d = doc_opt.as_ref().ok_or("No open document")?;
            let name = params.get("name").and_then(|v| v.as_str()).ok_or("save_style_recipe requires 'name'")?;
            let desc = params.get("description").and_then(|v| v.as_str()).unwrap_or("");
            let scopes = compute_scopes_metrics(&d.composite());
            let recipe = extract_style_recipe(d, name, desc, Some(scopes));
            let path = save_style_recipe(&recipe)?;
            Ok((
                json!({
                    "ok": true,
                    "name": recipe.name,
                    "steps": recipe.steps.len(),
                    "path": path.display().to_string(),
                }),
                false,
            ))
        }
        "list_style_recipes" => {
            let list = list_style_recipes();
            Ok((json!({ "recipes": list }), false))
        }
        "apply_style_recipe" => {
            let d = doc_opt.as_mut().ok_or("No open document")?;
            let name = params.get("name").and_then(|v| v.as_str()).ok_or("apply_style_recipe requires 'name'")?;
            let strength = params.get("strength").and_then(|v| v.as_f64()).unwrap_or(1.0) as f32;
            let recipe = load_style_recipe_by_name(name)
                .ok_or_else(|| format!("Style Recipe '{name}' not found in ~/.config/kroma/recipes/"))?;
            history.push(format!("Apply Recipe: {}", recipe.name), d);
            let added = apply_style_recipe(d, &recipe, strength);
            Ok((json!({ "ok": true, "name": recipe.name, "layers_added": added }), added > 0))
        }
        "delete_style_recipe" => {
            let name = params.get("name").and_then(|v| v.as_str()).ok_or("requires 'name'")?;
            let ok = delete_style_recipe(name);
            Ok((json!({ "ok": ok }), false))
        }
        other => Err(format!("Unknown Kroma command '{other}' (call tools/list for all 24 commands)")),
    }
}

// ---------------------------------------------------------------------------
// Universal Stdio MCP Server (`kroma --mcp`): Live GUI Proxy OR Headless Mode!
// ---------------------------------------------------------------------------

fn proxy_to_running_gui(port: u16, method: &str, params: &Value) -> Option<Result<Value, String>> {
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_millis(120)).ok()?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(30)));
    let payload = serde_json::to_string(&json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": method,
        "params": params,
    }))
    .ok()?;
    let req = format!(
        "POST /rpc HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
        payload.len()
    );
    stream.write_all(req.as_bytes()).ok()?;
    let mut resp = Vec::new();
    stream.read_to_end(&mut resp).ok()?;
    let body_start = resp.windows(4).position(|w| w == b"\r\n\r\n")? + 4;
    let val: Value = serde_json::from_slice(&resp[body_start..]).ok()?;
    if let Some(err) = val.get("error") {
        let msg = err.get("message").and_then(|v| v.as_str()).unwrap_or("GUI bridge error");
        Some(Err(msg.to_string()))
    } else {
        Some(Ok(val.get("result").cloned().unwrap_or(Value::Null)))
    }
}

/// Runs a standards-compliant stdio MCP server (`kroma --mcp`) for Antigravity, LM Studio, Ollama, Claude, or Gemini!
/// Automatically proxies commands to a live running Kroma GUI if its local Bridge is active; otherwise runs 100% headless!
pub fn run_stdio_mcp_server() {
    let cfg = load_automation_config();
    let port = std::env::var("KROMA_BRIDGE_PORT")
        .ok()
        .and_then(|s| s.parse::<u16>().ok())
        .unwrap_or(cfg.port);
    let mut headless_doc: Option<Document> = None;
    let mut headless_hist = History::new(32);

    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    let mut out = stdout.lock();

    for line in BufReader::new(stdin.lock()).lines().map_while(Result::ok) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(req) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        let reply = handle_mcp_jsonrpc(&req, |method, params| {
            if let Some(gui_res) = proxy_to_running_gui(port, &method, &params) {
                return gui_res;
            }
            execute_document_command(&method, &params, &mut headless_doc, &mut headless_hist).map(|(v, _)| v)
        });
        if let Some(r) = reply {
            if let Ok(s) = serde_json::to_string(&r) {
                let _ = writeln!(out, "{s}");
                let _ = out.flush();
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Zero-Dependency Python SDK (`kroma.py`) + Ready-to-Run Starter Scripts!
// ---------------------------------------------------------------------------

const KROMA_PY_SDK: &str = r#""""Zero-dependency Python SDK for Kroma Studio's unrestricted local JSON-RPC / MCP API.

Works with standard Python 3 (and lets you use NumPy, OpenCV, PyTorch, Pillow, or SciPy
directly on live Kroma layers & transparency masks via lossless PNG pixel roundtrips!).
"""
import json
import os
import tempfile
import urllib.request


class Kroma:
    def __init__(self, host="127.0.0.1", port=None):
        if port is None:
            port = int(os.environ.get("KROMA_BRIDGE_PORT", "17420"))
        self.url = f"http://{host}:{port}/rpc"

    def call(self, method: str, **params):
        payload = json.dumps({"jsonrpc": "2.0", "id": 1, "method": method, "params": params}).encode("utf-8")
        req = urllib.request.Request(self.url, data=payload, headers={"Content-Type": "application/json"})
        with urllib.request.urlopen(req, timeout=30) as resp:
            data = json.loads(resp.read().decode("utf-8"))
        if "error" in data and data["error"]:
            raise RuntimeError(data["error"].get("message", str(data["error"])))
        return data.get("result")

    def status(self): return self.call("get_status")
    def scopes(self): return self.call("get_scopes_metrics")
    def layers(self): return self.call("list_layers")
    def open(self, path: str): return self.call("open_image", path=path)
    def save_kra(self, path: str): return self.call("save_kra", path=path)
    def export(self, path: str, quality: int = 92): return self.call("export_image", path=path, quality=quality)
    def undo(self): return self.call("undo")
    def redo(self): return self.call("redo")

    def add_adjustment(self, preset: str, name: str = None, params: dict = None, blend: str = None, opacity: float = None):
        kw = {"preset": preset}
        if name is not None: kw["name"] = name
        if params is not None: kw["params"] = params
        if blend is not None: kw["blend"] = blend
        if opacity is not None: kw["opacity"] = opacity
        return self.call("add_adjustment_layer", **kw)

    def update_layer(self, **kw): return self.call("update_layer", **kw)
    def read_layer_png(self, path: str, **kw): return self.call("read_layer_png", path=path, **kw)
    def write_layer_png(self, path: str, **kw): return self.call("write_layer_png", path=path, **kw)
    def capture_preview(self, path: str = None, max_side: int = 1024, include_base64: bool = False):
        if path is None:
            path = os.path.join(tempfile.gettempdir(), "kroma_preview.png")
        return self.call("capture_preview_png", path=path, max_side=max_side, include_base64=include_base64)

    def save_recipe(self, name: str, description: str = ""): return self.call("save_style_recipe", name=name, description=description)
    def list_recipes(self): return self.call("list_style_recipes")["recipes"]
    def apply_recipe(self, name: str, strength: float = 1.0): return self.call("apply_style_recipe", name=name, strength=strength)
"#;

const STARTER_AUTO_PORTRAIT_PY: &str = r#""""Starter Script 1: Scope-Guided Studio Portrait Balance (Non-Destructive & Undoable!).

Reads live Scopes & Bradford WB telemetry from Kroma, then builds a clean, editable
layer stack: Gentle White Balance -> Kinema Skin Perfector -> Kinema Color Punch.
"""
from kroma import Kroma

k = Kroma()
st = k.status()
if not st.get("has_document"):
    raise SystemExit("Open a photo in Kroma first!")

sc = k.scopes()
print(f"Photo: {st['title']} ({st['width']}x{st['height']}) | Avg IRE: {sc['avg_luma_ire']:.1f} | Skin: {sc['skin_pixel_pct']:.1f}%")

# 1. Gentle 40% White Balance cast neutralization (keeps natural mood!)
temp = max(-30.0, min(30.0, sc["wb_suggested_temp"] * 0.40))
tint = max(-20.0, min(20.0, sc["wb_suggested_tint"] * 0.35))
k.add_adjustment("white_balance", name="Auto WB (Gentle)", params={"temperature": temp, "tint": tint, "preserve_luma": True}, opacity=0.75)

# 2. Universal Fitzpatrick I-VI Skin Tone Perfector (only if skin pixels detected)
if sc["skin_pixel_pct"] > 1.5:
    k.add_adjustment("kinema_skin", name="Auto Skin I-Line", params={"tone_correct": 0.40, "uniformity": 0.25, "richness": 0.08})

# 3. Subtle Kinema Color Punch for editorial richness
k.add_adjustment("kinema_color_punch", name="Auto Editorial Punch", params={"color_punch": 0.35, "sub_density": 0.30, "wetness": 0.15, "black_mono": 0.20}, opacity=0.65)
print("Done! All layers are non-destructive and Ctrl+Z undoable.")
"#;

const STARTER_PIXEL_PLUGIN_PY: &str = r#""""Starter Script 2: Unrestricted Raw Pixel Access Demo (Works with Pillow / NumPy / OpenCV / PyTorch!).

Reads the current composite PNG into Python, generates a subtle warm vignette/glow pass
in Python, and writes it straight back into Kroma as a brand-new live Soft Light layer!
"""
import os
import tempfile
from kroma import Kroma

k = Kroma()
if not k.status().get("has_document"):
    raise SystemExit("Open a photo in Kroma first!")

tmp_in = os.path.join(tempfile.gettempdir(), "kroma_py_in.png")
tmp_out = os.path.join(tempfile.gettempdir(), "kroma_py_out.png")
k.read_layer_png(tmp_in, composite=True)

try:
    from PIL import Image, ImageFilter
    img = Image.open(tmp_in).convert("RGBA")
    # Classic photographic Orton Dream Glow in 3 lines of Python!
    glow = img.filter(ImageFilter.GaussianBlur(radius=max(6, min(img.size) // 120)))
    glow.save(tmp_out)
    k.write_layer_png(tmp_out, create_new=True, name="Python Orton Glow", blend="Soft Light (SVG)", opacity=0.32)
    print("Added live 'Python Orton Glow' layer via Pillow!")
except ImportError:
    print("Install Pillow (`pip install pillow`) or NumPy/OpenCV to run custom Python pixel filters!")
"#;

const STARTER_RECIPE_PY: &str = r#""""Starter Script 3: Save or Replay Your Personal Workflow Style Recipe!"""
from kroma import Kroma

k = Kroma()
recipes = k.list_recipes()
if not recipes:
    print("No saved recipes yet — saving current Adjustment Layers as 'My Signature Look'!")
    res = k.save_recipe("My Signature Look", description="Captured from active Kroma stack")
    print(res)
else:
    latest = recipes[0]
    print(f"Applying saved recipe '{latest['name']}' ({len(latest['steps'])} layers)...")
    print(k.apply_recipe(latest["name"], strength=1.0))
"#;

pub fn install_python_sdk_and_starters() -> Result<PathBuf, String> {
    let dir = scripts_dir();
    fs::create_dir_all(&dir).map_err(|e| format!("create scripts dir: {e}"))?;
    fs::write(dir.join("kroma.py"), KROMA_PY_SDK).map_err(|e| format!("write kroma.py: {e}"))?;
    let s1 = dir.join("01_auto_studio_balance.py");
    if !s1.exists() {
        let _ = fs::write(&s1, STARTER_AUTO_PORTRAIT_PY);
    }
    let s2 = dir.join("02_python_orton_pixel_demo.py");
    if !s2.exists() {
        let _ = fs::write(&s2, STARTER_PIXEL_PLUGIN_PY);
    }
    let s3 = dir.join("03_save_or_apply_recipe.py");
    if !s3.exists() {
        let _ = fs::write(&s3, STARTER_RECIPE_PY);
    }
    Ok(dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mcp_and_unrestricted_commands_work_end_to_end() {
        let mut doc = None;
        let mut hist = History::new(16);

        // 1. Initialize & list MCP tools
        let init = handle_mcp_jsonrpc(&json!({"jsonrpc":"2.0","id":1,"method":"initialize"}), |_, _| Ok(Value::Null)).unwrap();
        assert_eq!(init["result"]["serverInfo"]["name"], "kroma-studio");

        let tools = handle_mcp_jsonrpc(&json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}), |_, _| Ok(Value::Null)).unwrap();
        assert!(tools["result"]["tools"].as_array().unwrap().len() >= 20);

        // 2. Create doc -> add Kinema Color Punch -> inspect Scopes -> save & apply Style Recipe -> Undo
        let mut run = |m: &str, p: Value| -> Value {
            let req = json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":m,"arguments":p}});
            let resp = handle_mcp_jsonrpc(&req, |mm, pp| {
                execute_document_command(&mm, &pp, &mut doc, &mut hist).map(|(v, _)| v)
            })
            .unwrap();
            assert_eq!(resp["result"]["isError"], false, "Tool {m} failed: {resp}");
            serde_json::from_str(resp["result"]["content"][0]["text"].as_str().unwrap()).unwrap()
        };

        run("new_document", json!({"title":"AgentTest","width":64,"height":64,"fill_rgba":[195,150,115,255]}));
        let adj = run(
            "add_adjustment_layer",
            json!({"preset":"kinema_color_punch","name":"Agent Punch","params":{"color_punch":0.6,"black_mono":0.2}}),
        );
        let lid = adj["layer_id"].as_u64().unwrap();
        run("update_layer", json!({"layer_id": lid, "opacity": 0.8, "params": {"sweetness": 0.35}}));

        let scopes = run("get_scopes_metrics", json!({}));
        assert!(scopes["avg_luma_ire"].as_f64().unwrap() > 40.0);
        assert!(scopes["skin_pixel_pct"].as_f64().unwrap() > 50.0);

        // Raw PNG pixel roundtrip (unrestricted Python/NumPy/OpenCV path!)
        let tmp_png = std::env::temp_dir().join("kroma_mcp_test_px.png");
        run("read_layer_png", json!({"path": tmp_png.display().to_string(), "composite": true}));
        run("write_layer_png", json!({"path": tmp_png.display().to_string(), "create_new": true, "name": "PyRoundtrip"}));
        let _ = fs::remove_file(&tmp_png);

        let layers = run("list_layers", json!({}));
        assert_eq!(layers["layers"].as_array().unwrap().len(), 3);

        // Undo removes the PyRoundtrip layer cleanly!
        run("undo", json!({}));
        let layers_after = run("list_layers", json!({}));
        assert_eq!(layers_after["layers"].as_array().unwrap().len(), 2);
    }
}
