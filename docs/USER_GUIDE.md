# Kroma Studio — Complete User Guide

Welcome to **Kroma Studio**! This guide covers every tool, filter layer, studio retouching workflow, color-management feature, and keyboard shortcut so you can jump right into editing photos.

---

## Table of Contents
1. [Getting Started & Workspace Layout](#1-getting-started--workspace-layout)
2. [Canvas Navigation, Drawing Tablets & Pop-up Wheel](#2-canvas-navigation-drawing-tablets--pop-up-wheel)
3. [Precision Rulers & Draggable Guides](#3-precision-rulers--draggable-guides)
4. [Layers, Groups, Masks & Blend Modes](#4-layers-groups-masks--blend-modes)
5. [Brushes & Mask Painting](#5-brushes--mask-painting)
6. [Studio Retouching Tools](#6-studio-retouching-tools)
7. [Transform, Crop, Selection, Gradient & Non-Destructive Liquify](#7-transform-crop-selection-gradient--non-destructive-liquify)
8. [Non-Destructive Filter & Fill Layers](#8-non-destructive-filter--fill-layers)
9. [Studio Color Calibration (White Balance & 24-Patch ColorChecker)](#9-studio-color-calibration-white-balance--24-patch-colorchecker)
10. [Studio Actions: Backdrop Clean, Wavelet Decompose & Local AI](#10-studio-actions-backdrop-clean-wavelet-decompose--local-ai)
11. [Color Management, Display ICC & Technical Scopes](#11-color-management-display-icc--technical-scopes)
12. [Saving (.kra), Exporting, EXIF & Linked File Layers](#12-saving-kra-exporting-exif--linked-file-layers)
13. [G'MIC-Qt & OpenFX 1.4 Plugins](#13-gmic-qt--openfx-14-plugins)
14. [Python Scripting, Style Recipes & AI Agentic Workflow (MCP)](#14-python-scripting-style-recipes--ai-agentic-workflow-mcp)
15. [Default Keyboard Shortcuts Reference](#15-default-keyboard-shortcuts-reference)

---

## 1. Getting Started & Workspace Layout

- **Opening Photos**: Drag and drop one or more images (JPEG, PNG, TIFF 8/16-bit, WebP, `.kra`, `.ora`) straight onto Kroma, use **`File → Open…`** (`Ctrl+O`), or pass file paths on the command line (`./Run-Kroma.sh photo.jpg`).
- **Multi-Document Tabs & Side-by-Side Color Matching**: Open multiple photos at once as tabs. Press **`Ctrl+Alt+V`** (or **`View → Split Canvas Side-by-Side`**) to view two images simultaneously—ideal for matching skin tones or color grading across a series.
- **Blender-Style Flexible Docking & Switchable Studio Tabs**:
  - Launches **Maximized** by default (`F11` toggles borderless fullscreen) with an adjustable, saved **UI Scale (`80% – 160%`)** under **`Settings → 🔍 UI Scale`**.
  - Switch between two Studio Tab layouts with one click (**`Settings → Dockers`** or the quick-switch icon in the panel): **Side Icon Bar** (Blender-style vertical icon gutter on the left edge, zero duplicate top tabs) or **Top Bar (Full Tabs + Compact Icons)**.
  - Drag any docker tab (*Layers*, *Adv. Color*, *Specific Color*, *Scopes*, *Brush Presets*, *Studio Actions*, *AI*, *OpenFX*) to split left/right/top/bottom, stack tabs together, or detach into a floating window.
  - Save and switch between your own workspace layouts under **`Settings → Workspaces / Layouts`**.
  - Press **`Tab`** to hide/show the slim left icon tool rail for distraction-free viewing.

---

## 2. Canvas Navigation, Drawing Tablets & Pop-up Wheel

Kroma follows **Krita muscle memory** so you can move seamlessly between Krita and Kroma:

| Action | Mouse / Keyboard | Drawing Tablet Stylus |
|---|---|---|
| **Pan Canvas** | `Middle-Drag` or `Space + Left-Drag` | Stylus lower button / pan button + drag |
| **Zoom In / Out** | `Mouse Wheel`, `Ctrl + Middle-Drag`, or `Ctrl + Left-Drag` | `Ctrl + Stylus Drag` |
| **Fit / 100% Zoom** | `2` (Fit) · `1` (100%) · Bottom zoom bar | Bottom zoom slider / `Fit` / `100%` |
| **Resize Brush Live** | `Shift + Left-Drag` (scales smoothly up to `2500 px`) or `[` / `]` | `Shift + Stylus Drag` |
| **Pick Color from Photo** | `Ctrl + Left-Click` (shows live color loupe ring) | `Ctrl + Stylus Tap` |
| **Pick Clone/Heal Source** | `Ctrl + Left-Click` (when Clone or Heal tool is active) | `Ctrl + Stylus Tap` |
| **Pop-up Radial Wheel** | `Right-Click` on canvas | Stylus right-click button |

### Two-Ring Pop-up Radial Wheel
Right-click anywhere on the canvas to open the **Two-Ring Radial Wheel**:
- **Inner Ring**: Tool categories (*Brushes*, *Retouch*, *Transform*, *Selection*, *Gradient*).
- **Outer Partial Ring**: Individual tools inside the selected category.
- **Collapsible Quick-Settings Drawer**: Adjust Size, Hardness, Opacity, Flow, and Pressure dynamics right next to the wheel without looking away from your subject. The wheel stays open while you adjust settings and closes cleanly when you move back onto the canvas.

### Drawing Tablet Support (Linux)
Kroma bridges **Wacom, Huion, XP-Pen**, and other pressure-sensitive tablets through XInput2 automatically when launched with `./Run-Kroma.sh`. Pressure-to-Size is **off by default** (so cloning, healing, and soft airbrushing stay predictable) and can be toggled per tool in the Tool Options or `F5` Brush Settings Editor.

---

## 3. Precision Rulers & Draggable Guides

- **Toggle Rulers**: **`Ctrl+R`** (or **`View → Show Rulers`**). Top and left `20 px` pixel rulers adapt tick intervals to your zoom level and display live cursor position needles.
- **Toggle Guides**: **`Ctrl+;`** (or **`View → Show Guides`**, or click the top-left **`px`** corner square).
- **Create a Guide**: Drag down from the **top ruler** for a Horizontal Guide, or drag right from the **left ruler** for a Vertical Guide.
- **Move a Guide**:
  - Grab its **ruler handle tab** at any time (even while painting with a brush).
  - Or drag directly on the canvas with **Move, Transform, Crop, Select, or Gradient** (or hold **`Alt` + drag** with any tool).
- **Snap While Placing**: Hold **`Shift`** while dragging a guide to snap to `10 px` increments and compositional landmarks (**25%**, **33.3%**, **50%**, **66.7%**, **75%**).
- **Delete a Guide**: Drag it back onto the ruler or off the canvas edge.
- **Snap Tools to Guides**: Move Layer (edges & center), Crop, Selection, and Gradient automatically snap to active guides when **`View → Guides → Snap Tools to Guides`** is enabled.
- **Quick Guide Presets**: **`View → Guides`** includes **Add Center Crosshair (50% H & V)**, **Add Rule of Thirds (33% / 66%)**, **Lock Guides**, and **Clear All Guides**. All guides are saved inside `.kra` projects.

---

## 4. Layers, Groups, Masks & Blend Modes

- **Full Krita Blend Modes**: All 29 blend modes including `Normal`, `Multiply`, `Screen`, `Overlay`, `Soft Light (SVG)`, `Hard Light`, `Color Dodge`, `Color Burn`, `Grain Merge`, `Grain Extract`, `Color`, `Luminosity`, `Saturation`, `Addition`, `Divide`, `Erase`, and more.
- **Multi-Selection & Groups**: `Ctrl+Click` or `Shift+Click` layers to select multiple, press **`Ctrl+G`** to group them, **`Ctrl+J`** to duplicate (including whole groups!), or **`Ctrl+E`** to merge selected layers or flatten a group. Drag and drop layers to reorder or nest inside groups.
- **Isolate Layer View**: Press **`Alt+I`** (or right-click a layer → **Isolate Layer**) to temporarily view *only* that layer without changing any layer's visibility checkmark. Press **`Alt+I`** again to return to the full stack.
- **Transparency Masks**:
  - Click **`+Mask`** (or right-click a layer) to attach a white (reveal-all) or black (hide-all) Transparency Mask.
  - Click the mask thumbnail to paint on the mask: **White reveals**, **Black hides** (press **`X`** to swap foreground/background colors, **`D`** to reset to pure White/Black).
  - Press **`Ctrl+I`** while editing a mask to invert it instantly (or invert layer colors when editing a paint layer).

---

## 5. Brushes & Mask Painting

- **Soft Brush (`B`)**: Butter-smooth Wash/Airbrush glazing engine for portrait dodge-and-burn, mask feathering, and backdrop blending. Supports huge radii (up to `2500 px` via `Shift+Drag`).
- **Color Smudge (`U`)**: Defaults to pure smudge blending for organic tone transitions.
- **Soft Eraser (`E`)**: Smoothly erases alpha on paint layers.
- **Brush Settings Editor (`F5`)**: Click **`F5`** or the active tool button on the top bar to customize Tip & Shape, Flow & Pressure curves, Scatter & Jitter, Color Smudge behavior, import `.gbr` tips, and save custom Brush Presets.
- **Top-Bar Color Switcher**: Quickly swap (`X`) or reset (`D`) White/Black right beside the Undo/Redo arrows, alongside full **Advanced Color Selector** (HSV wheel + triangle) and **Specific Color Selector** dockers.

---

## 6. Studio Retouching Tools

- **Clone Stamp (`S`)**: Hold **`Ctrl + Click`** to set the clone source, then paint. A live **ghost preview** appears directly inside your brush circle so you can align edges, fabric patterns, and seams accurately.
- **Healing Brush (`H`)**: Hold **`Ctrl + Click`** to sample clean skin or backdrop texture, then paint—blends sampled texture seamlessly into target lighting and color without blurring fine pores.
- **Spot Healing (`J`)**: Click or dab over dust spots, blemishes, or backdrop specks for instant texture-matched removal with no source point needed.
- **Patch Tool (Lasso)**: Draw a freehand loop around an unwanted object or wrinkle, then drag the loop over a clean matching region and release to seamlessly transplant texture and match lighting.
- **Wavelet Scale Brush (`W`)**: Purpose-built for retouching frequency-separation (`Grain Merge`) detail layers without creating "plastic" skin. Smoothly dampens stray specular blotches or uneven tones while preserving natural micro-texture.

---

## 7. Transform, Crop, Selection, Gradient & Non-Destructive Liquify

- **Move Layer (`T`)**: Drag to reposition the active layer or group; use **Arrow Keys** for `1 px` nudge (`Shift + Arrow` for `10 px`). Snaps to guides automatically.
- **Free Transform (`Ctrl+T`)**: Interactive corner scale, rotation, and translation handles with live preview on the canvas. If a **Selection** is active, Free Transform wraps tightly around the selection bounds! Press **`Enter`** to apply or **`Esc`** to cancel.
- **Crop Tool (`C`)**: Supports **Freeform**, **Original Ratio**, **1:1**, **4:5**, **2:3**, **16:9**, and custom aspect ratios, with selectable **Rule of Thirds** and **Golden Ratio** composition overlays. Press **`Enter`** to commit.
- **Selection Tools (`M`)**: Rectangle, Ellipse, and Freehand Lasso with **Replace / Add / Subtract** modes, animated marching-ants outline, **`Ctrl+Shift+I`** Invert Selection, **`Ctrl+Shift+A`** Deselect, and 1-click conversion into Layer Masks.
- **Gradient Tool (`G`)**: Drag directly on the canvas to paint linear or radial gradients—or aim a live non-destructive **Gradient Fill Layer** dynamically!
- **Liquify & Mesh Warp (`L`)**:
  - Sculpt directly on a paint layer with **Push**, **Freeze** (protect areas from warping), **Thaw**, and **Reconstruct** brushes.
  - **Non-Destructive Liquify Filter Layer**: Add **`+Filter → 🌀 Liquify Warp (Non-Destructive)…`** (or click **`✨ Save as Filter Layer`**) to store your mesh warp as a toggleable, maskable, re-editable filter layer with an adjustable **Warp Intensity (`0–200%`)** slider—saved cleanly inside `.kra` files!

---

## 8. Non-Destructive Filter & Fill Layers

Click **`+Filter`** at the bottom of the Layers docker (or right-click any layer → **Add Filter Layer**). Clicking the gear icon (`⚙`) or double-clicking a filter layer opens its spacious, live-updating **floating Properties Pop-up**:

| Filter Layer | What It Does Best |
|---|---|
| **AgX Filmic Tone & Roll-off** | Cinematic highlight compression in Oklab space—bright skin highlights and skies roll smoothly toward white without harsh clipping or yellow/cyan shifts. |
| **8-Hue Perceptual Color Mixer** | Independently tweak Hue, Saturation, and Luminance across 8 bands (*Red, Orange/Skin, Yellow, Green, Cyan, Blue, Purple, Magenta*) with neutral-backdrop protection. |
| **ColorChecker Calibration (24-Patch)** | Calibrates camera + studio lighting accuracy from a 24-patch chart and saves reusable Shoot Profiles (see [Section 9](#9-studio-color-calibration-white-balance--24-patch-colorchecker)). |
| **White Balance & Tint** | Linear-light Bradford Temperature & Tint with 1-click Neutral Gray Eyedropper (see [Section 9](#9-studio-color-calibration-white-balance--24-patch-colorchecker)). |
| **Kinema Color Punch** | Oklab perceptual vibrance, subtractive density, Wetness, Grit, Moody↔Sweet contrast, and Fitzpatrick skin-tone protection (`+Filter → 🎞 Kinema Optics & Color`). |
| **Kinema Neon & Anamorphic** | Horizontal 3-cascade Panavision/Kowa anamorphic lens flares, 4-point star filter, corner prism CA, Silver ENR, and dual-illuminant film moods (`+Filter → 🎞 Kinema Optics & Color`). |
| **Kinema Skin Perfector** | Universal Fitzpatrick I–VI Oklab I-Line skin tone alignment, Golden Bronze↔Rosy Peach balance, blotch uniformity, and natural face light lift (`+Filter → 🎞 Kinema Optics & Color`). |
| **Tone Curves (User Nodes)** | Master, true **Luminosity** (preserves skin hue/saturation), Red, Green, and Blue curves over a live histogram. **Single-click & drag** anywhere on the curve to add and shape a node in one stroke; right-click or press `Delete`/`Backspace` to remove an interior node. |
| **Exposure / Contrast** | EV exposure, contrast, highlight recovery, and shadow lift. |
| **Levels** | Input black/white, midtone gamma, and output range clamping. |
| **Hue / Saturation** | Global hue rotation, saturation, and lightness. |
| **Vibrance (Skin-Safe)** | Boosts muted colors first while protecting already-vivid colors and portrait skin tones. |
| **Color Balance** | Split Shadows / Midtones / Highlights RGB color grading. |
| **Black & White** | 6-channel photographic monochrome mixer (Red, Yellow, Green, Cyan, Blue, Magenta). |
| **Dodge & Burn** | Krita-style selective Shadows / Midtones / Highlights exposure lightening or darkening—pair with **`🎭 Mask Black (Paint Effect)`** to paint light & contour selectively! |
| **Gaussian Blur** | Fast separable blur with a 1-click **✨ Orton Glow Recipe** button. |
| **Lens Blur (Optical Bokeh)** | Circle, Hexagon (6-blade), or Octagon (8-blade) camera aperture simulation with specular highlight bloom. |
| **Liquify Warp** | Re-editable, maskable mesh warp filter layer. |
| **Solid & Gradient Fill (`+Fill`)** | Resolution-independent solid color or linear/radial gradient layers. |

---

## 9. Studio Color Calibration (White Balance & 24-Patch ColorChecker)

### White Balance & Tint Filter Layer
1. Add **`+Filter → 🌡 White Balance & Tint…`**.
2. Adjust **Temperature** (Cool Blue ↔ Warm Amber, with live approximate Kelvin readout) and **Tint** (Green ↔ Magenta), or pick a preset (*Warm Portrait*, *Golden Hour*, *Cool Studio*, *Fix Tungsten*, *Fix Fluorescent*).
3. **1-Click Neutral Gray / White Card Eyedropper**: Click **`🎯 Pick Neutral (Gray / White)`**, then click any neutral gray card, white paper backdrop, or neutral garment on the photo. Kroma averages a clean `5×5` patch directly below the filter layer and solves exact Temperature & Tint automatically.
4. Keep **Preserve Luminance** checked to adjust color warmth without shifting exposure or clipping highlights.

### 24-Patch ColorChecker Studio Calibration
Achieve studio-accurate skin tones and product colors across an entire shoot:
1. Open your reference frame containing an **X-Rite / Calibrite ColorChecker Classic 24** or **Datacolor SpyderCheckr 24**.
2. Add **`+Filter → 🎨 ColorChecker Calibration (24-Patch)…`** and select your chart model.
3. Click **`🎯 Place 4-Corner Chart Grid on Canvas`**.
4. Drag the 4 labeled corner handles onto the centers of the 4 corner squares:
   - **`1: Dark Skin (TL)`**
   - **`2: Cyan-Green (TR)`**
   - **`3: Black (BR)`**
   - **`4: White (BL)`**
   - *(Tip: Drag inside the grid to move the whole chart at once. Each of the 24 rings shows a small expected reference color dot inside so you can confirm orientation instantly!)*
5. Click **`✨ Calibrate 24 Patches`** (or press **`Enter`**). Kroma solves a linear-light 3×3 Color Correction Matrix in under 1 ms, reports **CIE L\*a\*b\* ΔE Before → After**, and displays a **6×4 split comparison grid** (top-left = reference target, bottom-right = your calibrated photo).
6. Enter a name (e.g., `Studio Strobe — White Paper`) and click **`💾 Save Profile`**. On every remaining photo from that shoot, simply add a ColorChecker Calibration layer and click your saved profile once!

---

## 10. Studio Actions: Backdrop Clean, Wavelet Decompose & Local AI

Open the **Studio Actions** docker for specialized photography operations with live preview and draggable before/after split comparison:
- **Studio Backdrop Cleaner**: Smooths blotches, folds, footprints, and uneven falloff on studio paper/cloth backdrops while preserving natural contact shadows and clean gradients.
- **Wavelet Decompose**: Splits your photo into a bit-exact multi-scale `Grain Merge` layer group (up to 8 detail scales + Residual color/tone base) with zero background texture exaggeration. Retouch tones on the Residual layer and texture on scale layers using the **Wavelet Scale Brush (`W`)**.
- **Optional Local AI Panel**: Point Kroma to any folder containing local ONNX models (**Settings / AI Model Folder Selector**—never locked to one directory) for 1-click subject/person mask generation, studio backdrop isolation, SAM click-to-select, and AI object removal.

---

## 11. Color Management, Display ICC & Technical Scopes

- **Image Properties (`Image → Properties…`)**: Convert between **8-bit Integer**, **16-bit Integer**, and **32-bit Float**, switch **sRGB vs. Linear Gamma**, and select your working gamut (**sRGB**, **Adobe RGB**, **ProPhoto RGB**, or **CMYK**).
- **Soft Proofing & Gamut Warning**: Press **`Ctrl+Y`** to preview CMYK print soft-proofing and **`Ctrl+Shift+Y`** to highlight out-of-gamut colors.
- **Image Scaling & Canvas Size**: Use **`Image → Scale Image…`** (with **Lanczos3**, **Bicubic**, or **Bilinear** interpolation) and **`Image → Canvas Size…`** with 9-point anchor positioning to extend studio compositions.
- **Calibrated Monitor ICC (`Settings → Display Color Management (ICC)…`)**: Auto-detects your OS/X11 `_ICC_PROFILE` or loads any custom `.icc`/`.icm` monitor profile. Display conversion happens strictly on screen upload so your document pixels, eyedropper, exports, and scopes stay 100% untouched.
- **Live Scopes Docker**: Real-time **RGB Histogram**, **Waveform**, and **Vectorscope** update automatically as you adjust curves, white balance, or color grading layers.

---

## 12. Saving (.kra), Exporting, EXIF & Linked File Layers

- **Save Project (`.kra`)**: **`Ctrl+S`** / **`Ctrl+Shift+S`** saves full 8/16-bit layers, groups, blend modes, masks, non-destructive filter/fill layers, and canvas guides in Krita-compatible `.kra` format with a progress indicator. Unsaved-change prompts protect your work when closing an image or quitting Kroma.
- **Export (`Ctrl+Shift+E`)**: Export to **JPEG**, **PNG (8/16-bit)**, **TIFF**, or **WebP** with adjustable format quality settings. Automatically defaults to your loaded filename and preserves camera **EXIF metadata** (with optional GPS privacy stripping).
- **Linked File Layers (`Layers → +File`)**: Embed external **`.svg`** (Inkscape / TraceDraw), **`.kra`**, **`.ora`**, or raster images (like watermarks or logos) as live-linked layers that scale, rotate, and auto-reload whenever the source file changes on disk.

---

## 13. G'MIC-Qt & OpenFX 1.4 Plugins

- **G'MIC-Qt (`Filters → G'MIC-Qt…`)**: Launches your installed `gmic_qt` suite on the active layer/composite and automatically imports multi-layer outputs back into Kroma with their designated blend modes intact.
- **OpenFX 1.4 (`OpenFX` Docker)**: Automatically discovers any standard OpenFX plugins installed on your system (`/usr/OFX/Plugins`, `~/.OFX/Plugins`), generates native sliders, and renders them into your layer stack. Video-only temporal plugins (stabilizers, retimers, etc.) are hidden by default and can be toggled with the **`Video-only`** checkbox. (If no OFX plugins are installed, Kroma stays clean and uncluttered.)

---

## 14. Python Scripting, Style Recipes & AI Agentic Workflow (MCP)

Kroma Studio includes a zero-dependency, loopback-only (`127.0.0.1`) automation bridge and standard **Model Context Protocol (MCP 2024-11-05)** server so power users, Python scripts, and AI agents can automate edits—with **0% idle CPU** and **100% `Ctrl+Z` undoability**.

- **Style Recipes (`Scripts → 🎨 Style Recipes`)**:
  - Save your visible Adjustment & Fill layer stack (plus live Scope telemetry) as a reusable JSON recipe in `~/.config/kroma/recipes/`.
  - Replay any saved recipe onto another photo in one click—or let an AI agent inspect and adapt your recipes to match a new shoot.
- **Unrestricted Python Scripting (`Scripts` Menu)**:
  - Click **`Scripts → 📦 Install Python SDK (kroma.py) & Starter Scripts`** to install the zero-dependency `kroma.py` client and 3 ready-to-run starter scripts in `~/.config/kroma/scripts/`.
  - Every `.py` file in that folder appears directly in the **`Scripts`** menu for 1-click execution.
  - Supports lossless **`read_layer_png`** / **`write_layer_png`** raw pixel and transparency mask roundtrips, so scripts can freely use **NumPy, OpenCV, Pillow, SciPy, or PyTorch** on live Kroma layers!
- **AI Agent Integration (`kroma --mcp`)**:
  - Open **`Settings → 🤖 Automation, Python & MCP Bridge…`** to start/stop the local bridge and copy the ready-to-paste **MCP Config JSON** or **HTTP MCP URL (`http://127.0.0.1:17420/mcp`)** for **LM Studio**, **Ollama**, **Antigravity**, or **Claude**.
  - Running `kroma --mcp` proxies seamlessly into your open Kroma GUI when the bridge is active, or runs 100% headlessly for batch pipelines—returning standard MCP `image` previews plus live Scopes metrics so vision models can see and refine every step.

---

## 15. Default Keyboard Shortcuts Reference

Every shortcut can be searched, customized, or reset under **`Settings → Keyboard Shortcuts…`**.

### File & Documents
| Shortcut | Action |
|---|---|
| `Ctrl+N` | New Canvas |
| `Ctrl+O` | Open Image / `.kra` Project |
| `Ctrl+S` | Save `.kra` Project |
| `Ctrl+Shift+S` | Save As `.kra` |
| `Ctrl+Shift+E` | Export Image (JPEG / PNG / TIFF / WebP) |
| `Ctrl+W` | Close Active Image |
| `Ctrl+Alt+V` | Split Canvas Side-by-Side |
| `Ctrl+Q` | Quit Kroma |

### Edit, Selection & Layers
| Shortcut | Action |
|---|---|
| `Ctrl+Z` / `Ctrl+Shift+Z` | Undo / Redo |
| `Ctrl+A` / `Ctrl+Shift+A` | Select All / Deselect |
| `Ctrl+I` | Invert Active Mask or Layer Colors |
| `Ctrl+Shift+I` | Invert Selection |
| `Delete` | Clear Selected Pixels |
| `Insert` | New Paint Layer |
| `Ctrl+J` | Duplicate Layer or Group |
| `Ctrl+G` | Group Selected Layers |
| `Ctrl+E` | Merge Selected Layers / Merge Down |
| `Alt+I` | Toggle Isolate Layer View |

### View & Guides
| Shortcut | Action |
|---|---|
| `Ctrl+R` | Toggle Canvas Rulers |
| `Ctrl+;` | Toggle Guide Lines |
| `1` / `2` | Zoom 100% / Fit Image to Canvas |
| `Ctrl++` / `Ctrl+-` | Zoom In / Zoom Out |
| `Tab` | Toggle Left Tool Rail |
| `F11` | Toggle Borderless Fullscreen |
| `Ctrl+Y` / `Ctrl+Shift+Y` | Toggle CMYK Soft Proof / Gamut Warning |

### Tools & Brushes
| Shortcut | Action |
|---|---|
| `B` | Soft Brush |
| `E` | Soft Eraser |
| `U` | Color Smudge |
| `S` | Clone Stamp (`Ctrl+Click` source) |
| `H` | Healing Brush (`Ctrl+Click` source) |
| `J` | Spot Healing |
| `W` | Wavelet Scale Brush |
| `T` | Move Layer |
| `Ctrl+T` | Free Transform |
| `C` | Crop Tool |
| `M` | Selection Tool |
| `G` | Gradient Tool |
| `L` | Liquify & Mesh Warp |
| `F5` | Brush Settings Editor |
| `[` / `]` or `Shift+Drag` | Decrease / Increase Brush Size |
| `I` / `O` | Decrease / Increase Opacity |
| `X` / `D` | Swap Foreground & Background / Reset Black & White |
