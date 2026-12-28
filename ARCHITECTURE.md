# Kroma — Architecture & Developer Guide

Kroma Studio is a **modular, pure-Rust photo editing and retouching studio** built around a clean **Frame + Modules** workspace architecture, inspired by Krita's canvas ergonomics and Blender's flexible split-panel docking.

## 1. The "Frame + Modules" Design
Think of Kroma like a **camera body** (`kroma-core`) with **interchangeable lenses** (`mod-*`). Every functional area lives in its own isolated crate with zero UI coupling:

| Crate | Role | Key Capabilities |
|---|---|---|
| `crates/kroma-core` | **The Core Frame** | `Document`, `Layer`, `LayerMask`, 29 Krita Blend Modes, 8/16/32-bit float pipeline, Linear/sRGB Gamma, sRGB/AdobeRGB/ProPhoto/CMYK gamuts, Display ICC parser, EXIF read/write, Bradford White Balance, 24-Patch ColorChecker CCM solver, AgX Filmic & Oklab 8-Hue Mixer, Undo/Redo `History`, and the Module traits (`ToolModule`, `FilterModule`, `ModuleRegistry`) |
| `crates/mod-brush` | **Brush Engine** | Airbrush Soft / Wash glazing, Color Smudge, Skin Pore Texture, Bristle, `.gbr` tip parser, Brush Presets, and Transparency Mask painting |
| `crates/mod-retouch` | **Studio Retouching** | Harmonic Clone Stamp, Poisson/Harmonic Healing Brush, Spot Healing, Freehand Patch Tool, and Anti-Plastic Wavelet Scale Brush |
| `crates/mod-backdrop` | **Backdrop Studio** | Studio Backdrop Cleaner (shadow-preserving tone leveling, seam/footprint speck removal, backdrop extension) |
| `crates/mod-wavelet` | **Frequency Separation** | Bit-exact multi-scale Wavelet Decompose (up to 8 scales + Residual in `Grain Merge`) |
| `crates/mod-transform` | **Geometry & Framing** | Move Layer, live Affine Free Transform, Selection-constrained transforms, Lanczos3/Bicubic scaling, Canvas Resize, and Rule-of-Thirds/Golden-Ratio Crop |
| `crates/mod-liquify` | **Mesh Warp & Liquify** | Push, Freeze, Thaw, and Reconstruct mesh sculpting — both direct and as a re-editable Non-Destructive Filter Layer |
| `crates/mod-kra` | **Project & File I/O** | Krita `.kra` read/write (8/16-bit tiles, groups, masks, filter layers, guides), OpenRaster `.ora`, and live-reloading Linked File Layers (`.svg`, `.kra`, `.ora`, images) |
| `crates/mod-gmic` | **G'MIC-Qt Bridge** | External `gmic_qt` filter suite integration with automatic multi-layer + blend-mode import |
| `crates/mod-ofx` | **OpenFX 1.4 Host** | Native cross-platform OFX plugin discovery, dynamic UI generation, and rendering |
| `crates/mod-ai` | **Optional Local AI** | Pluggable local ONNX model runner (subject/portrait segmentation, SAM click-to-select, AI object removal) with user-configurable model directory |
| `app` (`kroma`) | **The UI Shell** | `eframe` + `egui` + `egui_dock` flexible workspace, Krita Canvas, Two-Ring Pop-up Wheel, Rulers & Snapping Guides, Scopes (Histogram, Waveform, Vectorscope), XInput2 Drawing Tablet bridge, and customizable Shortcuts |

## 2. How Rust's `trait` = Plug-In Contract
In `crates/kroma-core/src/module.rs`, two lightweight traits decouple tools and filters from the UI shell:
- `pub trait ToolModule`: Interactive canvas tools implement `meta()`, `default_params()`, and `apply_stroke_segment(doc, from, to, params)`.
- `pub trait FilterModule`: Action filters implement `meta()`, `params()` (declarative sliders/toggles), and `apply(doc, values)`.

Because `app/` communicates through `ModuleRegistry`:
- **Coexistence**: Multiple implementations of a tool or filter can live side-by-side without conflict.
- **Fault Isolation**: Disabling any module in **Settings → Modules** leaves the rest of Kroma untouched.
- **Zero UI Boilerplate**: A new `FilterModule` automatically receives sliders, live preview, and split before/after comparison in the Studio Actions panel.

## 3. Building & Testing
```bash
git clone https://github.com/DanasAnis/kroma.git
cd kroma
cargo build --release
cargo test --release --workspace
./Run-Kroma.sh
```
