# Contributing to Kroma Studio

Thank you for your interest in **Kroma Studio**! Whether you are a Rust developer, a color-science enthusiast, a photographer with workflow feedback, or a Linux/Windows/macOS packager, your help is warmly welcome.

## Project Philosophy
1. **Photography-First Simplicity**: Every feature should earn its place in a real photo-editing or studio retouching workflow—no bloated menus or unnecessary complexity.
2. **Krita Canvas Ergonomics + Blender Docking**: Preserve intuitive muscle memory (right-click pop-up wheel, `Shift+Drag` brush sizing, `Ctrl+Click` color/source picking, flexible split panels).
3. **Lightweight & Fast**: Keep idle CPU near 0%, avoid unnecessary per-frame allocations, and ensure non-AI editing feels snappy even on modest laptop hardware.
4. **Modular Architecture**: New tools and filters should live cleanly inside `crates/mod-*` or `crates/kroma-core` without tangling UI code into pixel math. See [`ARCHITECTURE.md`](ARCHITECTURE.md) for the crate map.

## Ways to Help
- **Bug Reports & Workflow Feedback**: Open an issue describing your OS, drawing tablet (if any), steps to reproduce, and what you expected to happen.
- **New Tools & Filter Layers**: Implement `ToolModule` or `FilterModule` in a module crate, or add a non-destructive `AdjustmentSpec` variant to `kroma-core`.
- **Performance & SIMD / GPU Acceleration**: Optimize compositing, spatial blurs, or high-bit-depth pipelines while keeping results bit-accurate.
- **Cross-Platform Packaging**: Help maintain AppImage, Flatpak, Windows `.exe`/installer, or macOS `.app` builds.

## Development Workflow
1. Fork the repository and create a topic branch:
   ```bash
   git checkout -b feat/my-improvement
   ```
2. Make your changes cleanly with clear formatting (`cargo fmt`).
3. Verify zero warnings and all workspace tests pass in release mode:
   ```bash
   cargo build --release
   cargo test --release --workspace
   ```
4. Open a Pull Request explaining **what** changed, **why** it improves the photography workflow, and how you tested it.

## Transparency Note
Kroma Studio was originally prototyped and coded with AI assistance based on a real-world Linux photographer's workflow. Clean, idiomatic human-authored Rust contributions, refactors, code reviews, and architectural improvements are especially appreciated!
