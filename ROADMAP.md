# Kroma Studio — Roadmap

## Completed in v0.1 (11 Modular Crates · 28/28 Tests Passing)
- **Modular 11-Crate Rust Architecture**: `kroma-core`, `mod-brush`, `mod-retouch`, `mod-wavelet`, `mod-backdrop`, `mod-transform`, `mod-liquify`, `mod-gmic`, `mod-ofx`, `mod-ai`, `mod-kra`, plus `app`.
- **High-Bit Color Pipeline & Color Management**: 8-bit, 16-bit Integer & 32-bit Float pipeline; sRGB / Linear Gamma; sRGB, Adobe RGB, ProPhoto RGB & CMYK Soft Proofing / Gamut Warning; Calibrated Monitor Display ICC support.
- **Studio Color Science & Filter Layers**: AgX Filmic Tone & Highlight Roll-off, 8-Hue Perceptual Oklab Color Mixer, Linear-Light CIE Bradford White Balance & Tint (with 1-click Neutral Eyedropper), 24-Patch ColorChecker Calibration (X-Rite / Calibrite & SpyderCheckr + Reusable Shoot Profiles), User-Node Tone Curves (Master, Luminosity, R, G, B), Exposure/Contrast, Levels, Hue/Sat, Skin-Safe Vibrance, Color Balance, Black & White, Dodge & Burn, Gaussian Blur, Optical Lens Blur, Solid & Gradient Fill Layers, and Non-Destructive Liquify Warp.
- **Studio Retouching & Brush Engine**: Krita-DNA Brush Engine (`F5` Brush Settings Editor, Wash/Build-Up, Color Smudge, `.gbr` tips, pressure curves), 2-Ring Radial Pop-Up Wheel, 8-Scale Wavelet Decompose & Anti-Plastic Wavelet Brush, Studio Backdrop Cleaner, Clone / Harmonic Heal / Spot Heal / Patch Tools, Crop with Golden Ratio & Golden Spiral, Selection Tools, Gradients, and Live Free Transform.
- **Workflow & Ecosystem**: Full-Canvas Masonry Start Gallery & Recent Browser, Multi-Document Tabs & Blender-Style Split Views, Real-Time 60 FPS Broadcast Scopes (Vectorscope with 123° Skin Line, Waveform, RGB Parade, Histogram), Canvas Rulers & Snapping Guides, Native `.kra` & `.ora` Support, EXIF Read/Write, Linked File Layers, G'MIC-Qt Bridge, Native OpenFX 1.4 Host, Optional Local ONNX AI Models, Universal Linux XInput2 Drawing Tablet Support, and Diagnostic Error Log Viewer.

---

## Upcoming Ideas & Community Contributions Welcome
- **Camera RAW Support**: Direct `.ARW` / `.CR3` / `.NEF` / `.DNG` / `.RAF` demosaicing & 16-bit ingest (`rawloader` / `LibRaw`).
- **Cross-Platform Packaging & CI**: Automated Linux AppImage / `.deb`, Windows `.exe` installer, and macOS Universal builds via GitHub Actions.
- **GPU Compute Acceleration**: Optional `wgpu` compute shaders for instant full-resolution 45MP+ spatial filters and large-brush compositing.
- **3D LUT (`.cube`) Filter Layer**: Non-destructive creative film & studio grading LUT support.
- **Typography & Vector Shapes**: Non-destructive text layers, watermarks, and basic vector masks.
- **Batch Processing & Export Presets**: Apply saved ColorChecker Shoot Profiles or grading stacks across an entire session folder.
- **Plugin SDK Stabilization**: Clean ABI / dynamic module loading for community-authored Rust tools and filters.
