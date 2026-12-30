mod app;
mod automation;
mod brush_ui;
mod canvas;
mod canvas_tools;
mod color_selectors;
mod icons;
mod layers_panel;
mod layouts;
mod ofx_ui;
mod recent_gallery;
mod scopes;
mod shortcuts;
mod tablet;
mod ui_widgets;
mod wheel;

use app::KromaApp;

fn main() -> eframe::Result {
    // Universal MCP (Model Context Protocol 2024-11-05) stdio entry point:
    // `kroma --mcp` runs headlessly OR automatically proxies into a live Kroma GUI Bridge!
    if std::env::args().any(|a| a == "--mcp") {
        automation::run_stdio_mcp_server();
        return Ok(());
    }

    // On Linux, bridge through XWayland by default so winit 0.30 receives universal XInput2
    // drawing tablet events (Huion, Wacom, XP-Pen, etc.) even when launching `kroma` directly
    // without a wrapper script! (Set KROMA_NATIVE_WAYLAND=1 to opt into native Wayland.)
    #[cfg(target_os = "linux")]
    if std::env::var_os("KROMA_NATIVE_WAYLAND").is_none() {
        std::env::remove_var("WAYLAND_DISPLAY");
        std::env::remove_var("WAYLAND_SOCKET");
    }

    // Power-efficient by default on hybrid laptops: tell wgpu/Vulkan to pick the integrated
    // LowPower GPU (<1W, cool & silent on battery!) so the discrete NVIDIA/AMD dGPU sleeps
    // until an isolated AI worker actually needs it! Pass `--nvidia` or `KROMA_FORCE_NVIDIA=1`
    // to force HighPerformance discrete GPU rendering.
    let force_high_power = std::env::var("KROMA_FORCE_NVIDIA").is_ok_and(|v| v == "1")
        || std::env::args().any(|a| a == "--nvidia" || a == "--high-power");
    let power_pref = if force_high_power {
        eframe::wgpu::PowerPreference::HighPerformance
    } else {
        eframe::wgpu::PowerPreference::LowPower
    };
    let mut wgpu_setup = eframe::egui_wgpu::WgpuSetupCreateNew::without_display_handle();
    wgpu_setup.power_preference = power_pref;

    let app_icon = load_embedded_app_icon();
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("Kroma — Modular Photo Studio")
        .with_app_id("kroma")
        .with_inner_size([1520.0, 940.0])
        .with_min_inner_size([960.0, 620.0])
        .with_maximized(true)
        .with_drag_and_drop(true);
    if let Some(icon) = app_icon {
        viewport = viewport.with_icon(std::sync::Arc::new(icon));
    }

    let options = eframe::NativeOptions {
        viewport,
        wgpu_options: eframe::egui_wgpu::WgpuConfiguration {
            wgpu_setup: eframe::egui_wgpu::WgpuSetup::CreateNew(wgpu_setup),
            ..Default::default()
        },
        ..Default::default()
    };

    eframe::run_native(
        "Kroma",
        options,
        Box::new(|_cc| Ok(Box::new(KromaApp::new()))),
    )
}

fn load_embedded_app_icon() -> Option<egui::IconData> {
    const ICON_PNG: &[u8] = include_bytes!("../../assets/kroma-icon.png");
    let img = image::load_from_memory(ICON_PNG).ok()?.into_rgba8();
    let (width, height) = img.dimensions();
    Some(egui::IconData {
        rgba: img.into_raw(),
        width,
        height,
    })
}
