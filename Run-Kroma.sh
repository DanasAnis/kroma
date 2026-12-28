#!/usr/bin/env bash
set -euo pipefail
DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

# Force X11/XWayland in winit 0.30 (which removed WINIT_UNIX_BACKEND and checks WAYLAND_DISPLAY).
# Under XWayland, KDE/GNOME bridges EVERY libinput tablet (Wacom, Huion, XP-Pen, Gaomon, etc.)
# into universal XInput2 stylus/eraser events with full 16-bit hardware pressure & tilt!
unset WAYLAND_DISPLAY
unset WAYLAND_SOCKET

# Power-efficient by default on hybrid Optimus/Radeon laptops:
# Kroma automatically selects LowPower integrated GPU (<1W) and XWayland tablet support inside `kroma`.
# Pass `--nvidia` or `KROMA_FORCE_NVIDIA=1` only if you want discrete NVIDIA UI rendering.
if [[ "${KROMA_FORCE_NVIDIA:-0}" == "1" ]] || [[ "${1:-}" == "--nvidia" ]]; then
    export KROMA_FORCE_NVIDIA=1
    export __NV_PRIME_RENDER_OFFLOAD=1
    export __GLX_VENDOR_LIBRARY_NAME=nvidia
    export __VK_LAYER_NV_optimus=NVIDIA_only
fi

if [[ -x "$DIR/kroma" ]]; then
    exec "$DIR/kroma" "$@"
else
    exec "$DIR/target/release/kroma" "$@"
fi
