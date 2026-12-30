<p align="center">
  <img src="assets/kroma-wordmark.svg" alt="Kroma Studio" width="460" />
</p>

<p align="center">
  <strong>A modular, Krita-inspired photo editing &amp; studio retouching concept app written in Rust.</strong>
</p>

<p align="center">
  <em>Working concept · 8 / 16 / 32-bit float pipeline · Non-destructive filter layers · Studio portrait &amp; backdrop retouching · Drawing tablet support</em>
</p>

> [!NOTE]
> **Working Concept & AI Transparency:** Kroma Studio is a working concept application created entirely through collaboration with **Google Gemini AI** to fulfill a real-world Linux photography workflow. If you prefer strictly human-written code, we want you to know this upfront. All code and builds are provided **"as is"** under the GPL-3.0 License without warranty of any kind—please **back up important photos and projects** before editing.

---

<p align="center">
  <img src="docs/screenshots/Kroma-002.jpg" alt="Kroma Studio — Tone Curves, Live Waveform, Radial Pop-up Wheel & Non-Destructive Filter Layers" width="960" />
</p>

### Visual Tour

<table>
  <tr>
    <td width="50%" align="center">
      <img src="docs/screenshots/Kroma-001.jpg" alt="Masonry Start Gallery & Recent Projects Browser" /><br/>
      <sub><strong>Masonry Start Gallery</strong> — Instant aspect-preserving browser for recent <code>.kra</code> projects &amp; photos</sub>
    </td>
    <td width="50%" align="center">
      <img src="docs/screenshots/Kroma-003.jpg" alt="Side-by-Side Split Canvas & Radial Brush Wheel" /><br/>
      <sub><strong>Side-by-Side Color Matching</strong> — Dual canvas split, 2-ring Radial Pop-Up Wheel &amp; 8-Scale Wavelet stack</sub>
    </td>
  </tr>
  <tr>
    <td width="50%" align="center">
      <img src="docs/screenshots/Kroma-004.jpg" alt="Multi-Document Split Workspace & Live RGB Histogram" /><br/>
      <sub><strong>Multi-Project Split Docking</strong> — Edit &amp; compare multiple <code>.kra</code> projects live with RGB Histogram</sub>
    </td>
    <td width="50%" align="center">
      <img src="docs/screenshots/Kroma-005.jpg" alt="Precision Crop with Golden Spiral & Live Vectorscope" /><br/>
      <sub><strong>Precision Crop &amp; Vectorscope</strong> — Golden Spiral composition overlay + 123° Portrait Skin Tone I-Line</sub>
    </td>
  </tr>
  <tr>
    <td colspan="2" align="center">
      <img src="docs/screenshots/Kroma-006.jpg" alt="F5 Brush Settings Editor & Live RGB Parade" width="760" /><br/>
      <sub><strong>Krita-DNA Brush Engine (F5) &amp; Live RGB Parade</strong> — Butter-smooth Wash glazing, stylus pressure curve &amp; real-time 0–100 IRE scopes</sub>
    </td>
  </tr>
</table>

## Why Kroma?

Most open-source photo editors either chase sprawling Photoshop clones or focus primarily on digital painting. **Kroma Studio** takes a different path: it embraces **Krita's clean canvas ergonomics, brush feel, right-click pop-up wheel, and `.kra` compatibility**—paired with **Blender-style flexible split-panel docking**—and focuses 100% on what photographers and studio retouchers actually use every day.

Built in pure Rust with a modular **11-crate architecture**, Kroma is a working concept app designed for clean, responsive performance in day-to-day photo editing.

---

## Highlights

### Studio Color Science & Non-Destructive Filter Layers
- **AgX Filmic Tone & Highlight Roll-off**: Oklab hue-preserving filmic tone mapping with smooth highlight desaturation and zero harsh clipping.
- **8-Hue Perceptual Color Mixer**: Target Red, Orange/Skin, Yellow, Green, Cyan, Blue, Purple, and Magenta independently in Oklab space with automatic neutral-backdrop protection.
- **White Balance & Tint**: Linear-light CIE Bradford chromatic adaptation with **1-click Neutral Gray/White Card Eyedropper** (samples cleanly below the filter layer) and photographic presets.
- **24-Patch ColorChecker Calibration**: Interactive 4-corner perspective grid for **X-Rite / Calibrite Classic 24** and **SpyderCheckr 24**—solves a linear-light 3×3 Color Correction Matrix in `< 1 ms`, reports **CIE L\*a\*b\* ΔE Before → After**, and saves reusable **Shoot Profiles** you can apply to an entire photo session in one click.
- **Kinema Optics & Color Filter Layers**: Native pure-Rust non-destructive **Kinema Color Punch** (Oklab vibrance, subtractive density, Wetness, Grit, Moody↔Sweet, Fitzpatrick skin guard), **Kinema Neon & Anamorphic** (horizontal 3-cascade Panavision/Kowa lens flares, 4-pt star filter, corner prism CA, Silver ENR, dual-illuminant moods), and **Kinema Skin Perfector** (universal Fitzpatrick I–VI Oklab I-Line alignment & blotch uniformity).
- **Classic Studio Filter & Fill Layers**: Single-click & drag **Tone Curves** (Master, true **Luminosity**, R, G, B with live histogram backdrop), **Exposure / Contrast**, **Levels**, **Hue / Saturation**, skin-safe **Vibrance**, **Color Balance**, **Black & White**, Krita-style **Dodge & Burn** (Shadows / Midtones / Highlights), **Gaussian Blur**, **Optical Lens Blur (Bokeh)**, **Solid & Gradient Fill Layers**, and **Non-Destructive Liquify Warp**.

### Portrait & Studio Retouching
- **Studio Backdrop Cleaner**: Smoothly levels uneven studio paper/cloth backdrops, cleans scuffs and specks, and preserves natural subject shadows.
- **Bit-Exact Wavelet Decompose**: Multi-scale frequency separation (up to 8 scales in `Grain Merge`) + an anti-plastic **Wavelet Scale Brush** for natural skin texture work.
- **Precision Clone, Heal, Spot Heal & Patch Tools**: Live ghost preview inside the brush outline, `Ctrl+Click` source picking, and texture-preserving harmonic blending.
- **Krita-DNA Brush Engine**: Butter-smooth Wash/Airbrush glazing, Color Smudge, Skin Pore Texture, `.gbr` brush tip support, and the `F5` **Brush Settings Editor**.

### Professional Workflow & Color Management
- **8-bit, 16-bit Integer & 32-bit Float** internal pixel pipeline with **sRGB / Linear Gamma** and **sRGB, Adobe RGB, ProPhoto RGB, and CMYK Soft Proofing / Gamut Warning**.
- **Calibrated Monitor Display ICC**: Auto-detects your X11/OS display profile or loads any `.icc`/`.icm` profile for accurate color on wide-gamut monitors without altering pixel data or scopes.
- **Live Technical Scopes**: Real-time 60 FPS **RGB Histogram**, **Luma/RGB Waveform**, **RGB Parade**, and **Vectorscope** (with 123° Portrait Skin Tone I-Line) that update live as you drag sliders, curves, or OpenFX previews.
- **Full-Canvas Masonry Start Gallery**: Fast, non-blocking visual browser for recently opened, saved (`.kra`/`.ora`), and exported photos & projects with memorized Masonry / List layout preferences.
- **Canvas Rulers & Snapping Guides**: Adaptive pixel rulers (`Ctrl+R`), draggable horizontal/vertical guides (`Ctrl+;`), `Shift` landmark snapping (25% / 33% / 50% / 66% / 75%), and `.kra` persistence.
- **Multi-Document Tabs & Side-by-Side Split Canvas**: Compare or color-match multiple photos live in one window.
- **Krita `.kra`, OpenRaster `.ora`, EXIF & Linked File Layers**: Non-destructive `.kra` saving/loading, JPEG/PNG/TIFF/WebP export with quality sliders and preserved EXIF metadata, plus live-reloading linked `.svg`/`.kra`/image layers.
- **Universal Drawing Tablet Support**: Native Linux XInput2 bridge for **Wacom, Huion, XP-Pen**, and other pressure-sensitive tablets.
- **Workspace Ergonomics**: Starts **Maximized** (`F11` toggles borderless fullscreen), persisted **UI Scale (`80% – 160%`)**, and dual switchable Studio Tab styles (**Blender-style Left Vertical Icon Bar** or **Top Compact Icon Tabs**).
- **Unrestricted Python Scripting, Style Recipes & AI Agentic Workflow (MCP)**: Built-in zero-dependency loopback JSON-RPC + **MCP (Model Context Protocol 2024-11-05)** server (`kroma --mcp` for live GUI or headless mode), **Style Recipes** to save & replay your grading stacks, and the `Scripts` menu with a 1-click `kroma.py` SDK + raw PNG layer/mask roundtrips for NumPy, OpenCV, Pillow, or PyTorch — ready for both online AI (Gemini/Antigravity, Claude) and local vision models (LM Studio, Ollama).
- **Extensible**: Integrates with **G'MIC-Qt**, **OpenFX 1.4** plugins (auto-filtering video-only temporal effects by default), and optional local **ONNX AI** models (subject masks, backdrop segmentation, click-to-select, object removal) from any folder you choose.

---

## Quick Start (Linux)

### Option 1: Download Prebuilt Binary / AppImage (No Compiling!)
Grab the latest release from the **[GitHub Releases page](https://github.com/DanasAnis/kroma/releases)**:
1. Download **`Kroma-Studio-x86_64.AppImage`** (single-file Linux app).
2. Make it executable (`chmod +x Kroma-Studio-x86_64.AppImage`, or right-click → *Properties → Permissions → Allow executing file as program*).
3. Double-click to launch!

*(If your distro does not have FUSE installed for AppImages, download **`Kroma-Studio-linux-x86_64.tar.gz`**, extract it, and run `./Run-Kroma.sh` or `./kroma` directly.)*

### Option 2: Build from Source

#### Prerequisites
- **Rust** toolchain (`rustup` / `cargo` 1.80+)
- System development headers (Debian/Ubuntu example):
  ```bash
  sudo apt install build-essential pkg-config libx11-dev libxi-dev libxrandr-dev \
    libxcursor-dev libxcb-shape0-dev libxcb-xfixes0-dev libgtk-3-dev
  ```
- *(Optional)* `gmic-qt` installed on your system for G'MIC filter suite integration.

#### Build & Run
```bash
git clone https://github.com/DanasAnis/kroma.git
cd kroma
cargo build --release
./Run-Kroma.sh
```

> **Tip (Hybrid NVIDIA Laptops):** `./Run-Kroma.sh` runs on your integrated GPU by default with XInput2 drawing tablet support. Pass `./Run-Kroma.sh --nvidia` if you prefer discrete NVIDIA rendering.

#### Run the Test Suite
```bash
cargo test --release --workspace
```

---

## Documentation
- **[Complete User Guide (`docs/USER_GUIDE.md`)](docs/USER_GUIDE.md)** — Detailed walkthrough of every tool, filter layer, retouching workflow, ColorChecker calibration, and keyboard shortcuts.
- **[Architecture Guide (`ARCHITECTURE.md`)](ARCHITECTURE.md)** — How Kroma's 11-crate modular "Frame + Modules" design works.
- **[Contributing (`CONTRIBUTING.md`)](CONTRIBUTING.md)** — How to get involved, report bugs, or build new tool/filter modules.

---

<details>
<summary><strong>A Note from the Creator</strong></summary>

<br>

We live in fascinating times, when ideas that once felt out of reach for everyday people can finally become reality. For years, as a photographer using Linux as my daily OS, I struggled to find an application that truly fit my photo-editing needs. One app came remarkably close: **Krita**. The way its developers shaped Krita’s interface and workflow made it an almost ideal photo editor—all it lacked was a toolset tailored specifically for photography. Understandably, Krita’s team and community chose to stay focused on digital painting and animation, leaving GIMP as the main alternative. Unfortunately, GIMP’s development never quite moved in the direction most photographers hoped for; it felt stalled for years, with many essential features arriving a decade too late.

All that time, I kept wondering why so many projects in the Linux community tried to replicate Photoshop when Krita’s foundation was already so strong. I couldn't understand why no one with coding skills had created a photography-focused fork of Krita.

Having no programming background myself, I simply adapted and spent years editing my photos in Krita using tools never designed for photo retouching—and still managed to build a workflow I loved. Now, in the age of AI, I was finally able to bring a long-held dream to life: with the help of Gemini AI, I created **Kroma**, a photo-editing application inspired by Krita and its workflow.

I built Kroma for myself, my own needs, and my own workflow, but I’m sharing it publicly in the hope that others will find it interesting—and perhaps even want to join its development. While so many efforts focus on cloning Photoshop, I believe there is room for something much better—an app that, with the right direction, could rival or surpass the industry giants. Over the years, I’ve noticed that most people don’t use even half of what massive all-in-one suites offer. Instead of chasing another bloated clone, I wanted to see what a focused, photography-first version of Krita would look like.

Kroma is still in a very early stage, yet it already fulfills my own editing needs. I’ve successfully edited many photos with it, and it works wonderfully for me. It would be amazing to watch it evolve and become useful to others too—and if experienced software developers decide to step in and help grow it, it could become something truly special.

To be completely transparent, this application was coded entirely with AI. In my eyes, though, this is one of the best possible uses of AI: empowering people who have carried clear visions and practical ideas for years—without the technical means to build them—to finally create useful, original tools.

</details>

---

## Support This Project

Kroma Studio is completely free and open-source. Designing, testing, and refining this application takes meaningful time and resources—if Kroma inspires you or helps your photography workflow and you would like to support ongoing development, any contribution via **[PayPal](https://paypal.me/DanasAnis)** is deeply appreciated. Thank you!

---

## Disclaimer

> Kroma Studio is a working concept application created entirely with AI assistance (**Google Gemini**) to solve a real-world Linux photo-editing workflow, and is shared publicly in the hope that others find it useful or would like to help evolve it. All code and prebuilt binaries are provided **"as is"** under the GNU General Public License v3.0, without warranty of any kind. We cannot accept responsibility for crashes, unexpected behavior, or data loss—please **back up important photos and projects** before editing.

---

## License

Kroma Studio is free, open-source software licensed under the **GNU General Public License v3.0 (GPL-3.0)** — see [LICENSE](LICENSE) for details.
