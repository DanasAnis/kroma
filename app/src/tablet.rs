//! Universal Linux Drawing Tablet Driver (Krita-style XInput2 Architecture).
//!
//! Works with ANY Linux-supported tablet brand — Wacom, Huion, XP-Pen, Gaomon, Veikk,
//! OpenTabletDriver — because it speaks the standard XInput2 protocol (`libX11.so.6` + `libXi.so.6`)
//! instead of brand-specific drivers!
//!
//! Features:
//! - Automatic discovery of every stylus & eraser device exposing a Pressure valuator
//! - Live USB hot-plug support (`XI_HierarchyChanged`) — plug in a Huion/Wacom while Kroma is open!
//! - Reads real 16-bit hardware pressure (`0.0..=1.0`) + Eraser-end detection
//! - Works on native X11 AND KDE/GNOME Wayland (via XWayland with `unset WAYLAND_DISPLAY`)

use std::collections::HashMap;
use std::ffi::{c_char, c_double, c_int, c_uchar, c_ulong, c_void, CStr};
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Clone, Debug)]
pub struct TabletSnapshot {
    pub connected: bool,
    pub device_name: String,
    pub stylus_active: bool,
    pub is_eraser: bool,
    pub pressure: f32,
}

struct SharedTablet {
    connected: AtomicBool,
    is_eraser: AtomicBool,
    pressure_bits: AtomicU32, // f32::to_bits()
    last_event_ms: AtomicU64,
    device_name: Mutex<String>,
}

pub struct TabletMonitor {
    shared: Arc<SharedTablet>,
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

impl TabletMonitor {
    pub fn start() -> Self {
        let shared = Arc::new(SharedTablet {
            connected: AtomicBool::new(false),
            is_eraser: AtomicBool::new(false),
            pressure_bits: AtomicU32::new(1.0f32.to_bits()),
            last_event_ms: AtomicU64::new(0),
            device_name: Mutex::new("No tablet detected".into()),
        });

        #[cfg(target_os = "linux")]
        {
            let bg = Arc::clone(&shared);
            let _ = std::thread::Builder::new()
                .name("kroma-xinput2-tablet".into())
                .spawn(move || {
                    if let Err(e) = run_xinput2_loop(bg) {
                        eprintln!("[kroma-tablet] XInput2 inactive: {e}");
                    }
                });
        }

        Self { shared }
    }

    pub fn snapshot(&self) -> TabletSnapshot {
        let connected = self.shared.connected.load(Ordering::Relaxed);
        let last = self.shared.last_event_ms.load(Ordering::Relaxed);
        let age_ms = now_ms().saturating_sub(last);
        let stylus_active = connected && last > 0 && age_ms < 320;
        let pressure = if stylus_active {
            f32::from_bits(self.shared.pressure_bits.load(Ordering::Relaxed)).clamp(0.0, 1.0)
        } else {
            1.0
        };
        let is_eraser = stylus_active && self.shared.is_eraser.load(Ordering::Relaxed);
        let device_name = self
            .shared
            .device_name
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default();

        TabletSnapshot {
            connected,
            device_name,
            stylus_active,
            is_eraser,
            pressure,
        }
    }
}

#[cfg(target_os = "linux")]
mod xi2 {
    use super::*;

    pub const XI_ALL_DEVICES: c_int = 0;
    pub const XI_ALL_MASTER_DEVICES: c_int = 1;
    pub const XI_VALUATOR_CLASS: c_int = 2;
    pub const GENERIC_EVENT: c_int = 35;
    pub const XI_HIERARCHY_CHANGED: c_int = 11;
    pub const XI_RAW_BUTTON_PRESS: c_int = 15;
    pub const XI_RAW_BUTTON_RELEASE: c_int = 16;
    pub const XI_RAW_MOTION: c_int = 17;

    #[repr(C)]
    pub struct XIAnyClassInfo {
        pub class_type: c_int,
        pub sourceid: c_int,
    }

    #[repr(C)]
    pub struct XIValuatorClassInfo {
        pub class_type: c_int,
        pub sourceid: c_int,
        pub number: c_int,
        pub label: c_ulong,
        pub min: c_double,
        pub max: c_double,
        pub value: c_double,
        pub resolution: c_int,
        pub mode: c_int,
    }

    #[repr(C)]
    pub struct XIDeviceInfo {
        pub deviceid: c_int,
        pub name: *mut c_char,
        pub use_kind: c_int,
        pub attachment: c_int,
        pub enabled: c_int,
        pub num_classes: c_int,
        pub classes: *mut *mut XIAnyClassInfo,
    }

    #[repr(C)]
    pub struct XIEventMask {
        pub deviceid: c_int,
        pub mask_len: c_int,
        pub mask: *mut c_uchar,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    pub struct XGenericEventCookie {
        pub event_type: c_int,
        pub serial: c_ulong,
        pub send_event: c_int,
        pub display: *mut c_void,
        pub extension: c_int,
        pub evtype: c_int,
        pub cookie: u32,
        pub data: *mut c_void,
    }

    #[repr(C)]
    pub struct XIValuatorState {
        pub mask_len: c_int,
        pub mask: *mut c_uchar,
        pub values: *mut c_double,
    }

    #[repr(C)]
    pub struct XIRawEvent {
        pub event_type: c_int,
        pub serial: c_ulong,
        pub send_event: c_int,
        pub display: *mut c_void,
        pub extension: c_int,
        pub evtype: c_int,
        pub time: c_ulong,
        pub deviceid: c_int,
        pub sourceid: c_int,
        pub detail: c_int,
        pub flags: c_int,
        pub valuators: XIValuatorState,
        pub raw_values: *mut c_double,
    }

    #[repr(C)]
    pub union XEvent {
        pub event_type: c_int,
        pub xcookie: XGenericEventCookie,
        pub pad: [c_ulong; 24],
    }

    #[inline]
    pub fn xi_set_mask(mask: &mut [c_uchar], event: c_int) {
        let byte = (event >> 3) as usize;
        if byte < mask.len() {
            mask[byte] |= 1u8 << (event & 7);
        }
    }

    #[inline]
    pub fn xi_mask_is_set(mask: *const c_uchar, mask_len: c_int, bit: c_int) -> bool {
        if mask.is_null() || bit < 0 {
            return false;
        }
        let byte = (bit >> 3) as usize;
        if byte >= mask_len.max(0) as usize {
            return false;
        }
        unsafe { (*mask.add(byte) & (1u8 << (bit & 7))) != 0 }
    }
}

#[cfg(target_os = "linux")]
#[derive(Clone, Debug)]
struct StylusInfo {
    pressure_valuator: c_int,
    min: f64,
    max: f64,
    is_eraser: bool,
}

#[cfg(target_os = "linux")]
fn run_xinput2_loop(shared: Arc<SharedTablet>) -> Result<(), String> {
    use libloading::Library;
    use xi2::*;

    unsafe {
        let libx11 = Library::new("libX11.so.6").map_err(|e| format!("libX11: {e}"))?;
        let libxi = Library::new("libXi.so.6").map_err(|e| format!("libXi: {e}"))?;

        let x_open_display: libloading::Symbol<unsafe extern "C" fn(*const c_char) -> *mut c_void> =
            libx11.get(b"XOpenDisplay\0").map_err(|e| e.to_string())?;
        let x_default_screen: libloading::Symbol<unsafe extern "C" fn(*mut c_void) -> c_int> =
            libx11.get(b"XDefaultScreen\0").map_err(|e| e.to_string())?;
        let x_root_window: libloading::Symbol<unsafe extern "C" fn(*mut c_void, c_int) -> c_ulong> =
            libx11.get(b"XRootWindow\0").map_err(|e| e.to_string())?;
        let x_query_extension: libloading::Symbol<
            unsafe extern "C" fn(*mut c_void, *const c_char, *mut c_int, *mut c_int, *mut c_int) -> c_int,
        > = libx11.get(b"XQueryExtension\0").map_err(|e| e.to_string())?;
        let x_get_atom_name: libloading::Symbol<unsafe extern "C" fn(*mut c_void, c_ulong) -> *mut c_char> =
            libx11.get(b"XGetAtomName\0").map_err(|e| e.to_string())?;
        let x_free: libloading::Symbol<unsafe extern "C" fn(*mut c_void) -> c_int> =
            libx11.get(b"XFree\0").map_err(|e| e.to_string())?;
        let x_next_event: libloading::Symbol<unsafe extern "C" fn(*mut c_void, *mut XEvent) -> c_int> =
            libx11.get(b"XNextEvent\0").map_err(|e| e.to_string())?;
        let x_get_event_data: libloading::Symbol<
            unsafe extern "C" fn(*mut c_void, *mut XGenericEventCookie) -> c_int,
        > = libx11.get(b"XGetEventData\0").map_err(|e| e.to_string())?;
        let x_free_event_data: libloading::Symbol<
            unsafe extern "C" fn(*mut c_void, *mut XGenericEventCookie),
        > = libx11.get(b"XFreeEventData\0").map_err(|e| e.to_string())?;
        let x_flush: libloading::Symbol<unsafe extern "C" fn(*mut c_void) -> c_int> =
            libx11.get(b"XFlush\0").map_err(|e| e.to_string())?;

        let xi_query_version: libloading::Symbol<
            unsafe extern "C" fn(*mut c_void, *mut c_int, *mut c_int) -> c_int,
        > = libxi.get(b"XIQueryVersion\0").map_err(|e| e.to_string())?;
        let xi_query_device: libloading::Symbol<
            unsafe extern "C" fn(*mut c_void, c_int, *mut c_int) -> *mut XIDeviceInfo,
        > = libxi.get(b"XIQueryDevice\0").map_err(|e| e.to_string())?;
        let xi_free_device_info: libloading::Symbol<unsafe extern "C" fn(*mut XIDeviceInfo)> =
            libxi.get(b"XIFreeDeviceInfo\0").map_err(|e| e.to_string())?;
        let xi_select_events: libloading::Symbol<
            unsafe extern "C" fn(*mut c_void, c_ulong, *mut XIEventMask, c_int) -> c_int,
        > = libxi.get(b"XISelectEvents\0").map_err(|e| e.to_string())?;

        let dpy = x_open_display(ptr::null());
        if dpy.is_null() {
            return Err("XOpenDisplay returned null".into());
        }

        let mut xi_opcode: c_int = 0;
        let mut first_ev: c_int = 0;
        let mut first_err: c_int = 0;
        let ext_name = b"XInputExtension\0";
        if x_query_extension(dpy, ext_name.as_ptr() as *const c_char, &mut xi_opcode, &mut first_ev, &mut first_err) == 0 {
            return Err("XInputExtension unavailable".into());
        }
        let mut major = 2;
        let mut minor = 2;
        xi_query_version(dpy, &mut major, &mut minor);

        // Helper closure to discover / re-discover ALL tablet devices (Wacom, Huion, XP-Pen, etc.)
        let discover = || -> (HashMap<c_int, StylusInfo>, String) {
            let mut num_devs: c_int = 0;
            let devs = xi_query_device(dpy, XI_ALL_DEVICES, &mut num_devs);
            let mut map = HashMap::new();
            let mut best_name = String::new();
            if !devs.is_null() && num_devs > 0 {
                for i in 0..(num_devs as usize) {
                    let dev = &*devs.add(i);
                    let name = if !dev.name.is_null() {
                        CStr::from_ptr(dev.name).to_string_lossy().to_string()
                    } else {
                        String::new()
                    };
                    let low = name.to_ascii_lowercase();
                    let is_eraser = low.contains("eraser");

                    for c_idx in 0..(dev.num_classes.max(0) as usize) {
                        let cls_ptr = *dev.classes.add(c_idx);
                        if cls_ptr.is_null() {
                            continue;
                        }
                        if (*cls_ptr).class_type == XI_VALUATOR_CLASS {
                            let val = &*(cls_ptr as *const XIValuatorClassInfo);
                            if val.label != 0 {
                                let atom_c = x_get_atom_name(dpy, val.label);
                                if !atom_c.is_null() {
                                    let label = CStr::from_ptr(atom_c).to_string_lossy().to_ascii_lowercase();
                                    x_free(atom_c as *mut c_void);
                                    if label.contains("pressure") && val.max > val.min {
                                        map.insert(
                                            dev.deviceid,
                                            StylusInfo {
                                                pressure_valuator: val.number,
                                                min: val.min,
                                                max: val.max,
                                                is_eraser,
                                            },
                                        );
                                        if best_name.is_empty() || (!is_eraser && (low.contains("stylus") || low.contains("pen"))) {
                                            best_name = name.clone();
                                        }
                                        break;
                                    }
                                }
                            }
                        }
                    }
                }
                xi_free_device_info(devs);
            }
            (map, best_name)
        };

        let (mut styluses, first_name) = discover();
        let update_shared_info = |map: &HashMap<c_int, StylusInfo>, name: &str| {
            let ok = !map.is_empty();
            shared.connected.store(ok, Ordering::Relaxed);
            if let Ok(mut g) = shared.device_name.lock() {
                *g = if ok {
                    if name.is_empty() { "Tablet Stylus".into() } else { name.to_string() }
                } else {
                    "No tablet detected".into()
                };
            }
        };
        update_shared_info(&styluses, &first_name);

        // Subscribe to Raw Motion/Buttons on ALL MASTER DEVICES + HierarchyChanged on ALL DEVICES (USB hot-plug!)
        let screen = x_default_screen(dpy);
        let root = x_root_window(dpy, screen);

        let mut master_mask = [0u8; 8];
        xi_set_mask(&mut master_mask, XI_RAW_MOTION);
        xi_set_mask(&mut master_mask, XI_RAW_BUTTON_PRESS);
        xi_set_mask(&mut master_mask, XI_RAW_BUTTON_RELEASE);

        let mut hier_mask = [0u8; 8];
        xi_set_mask(&mut hier_mask, XI_HIERARCHY_CHANGED);

        let mut masks = [
            XIEventMask {
                deviceid: XI_ALL_MASTER_DEVICES,
                mask_len: master_mask.len() as c_int,
                mask: master_mask.as_mut_ptr(),
            },
            XIEventMask {
                deviceid: XI_ALL_DEVICES,
                mask_len: hier_mask.len() as c_int,
                mask: hier_mask.as_mut_ptr(),
            },
        ];
        xi_select_events(dpy, root, masks.as_mut_ptr(), masks.len() as c_int);
        x_flush(dpy);

        let mut ev = XEvent { pad: [0; 24] };
        loop {
            x_next_event(dpy, &mut ev);
            if ev.event_type == GENERIC_EVENT {
                let cookie = &mut ev.xcookie;
                if cookie.extension == xi_opcode && x_get_event_data(dpy, cookie) != 0 {
                    if !cookie.data.is_null() {
                        if cookie.evtype == XI_HIERARCHY_CHANGED {
                            // USB tablet plugged/unplugged (e.g. Huion/Wacom hot-plug!)
                            let (new_map, new_name) = discover();
                            styluses = new_map;
                            update_shared_info(&styluses, &new_name);
                        } else if cookie.evtype == XI_RAW_MOTION
                            || cookie.evtype == XI_RAW_BUTTON_PRESS
                            || cookie.evtype == XI_RAW_BUTTON_RELEASE
                        {
                            let raw = &*(cookie.data as *const XIRawEvent);
                            if let Some(info) = styluses.get(&raw.sourceid) {
                                let val_idx = info.pressure_valuator;
                                if xi_mask_is_set(raw.valuators.mask, raw.valuators.mask_len, val_idx) {
                                    let mut packed = 0usize;
                                    for b in 0..val_idx {
                                        if xi_mask_is_set(raw.valuators.mask, raw.valuators.mask_len, b) {
                                            packed += 1;
                                        }
                                    }
                                    // Prefer cooked valuators.values; fall back to raw_values if needed
                                    let val_ptr = if !raw.valuators.values.is_null() {
                                        raw.valuators.values
                                    } else {
                                        raw.raw_values
                                    };
                                    if !val_ptr.is_null() {
                                        let v = *val_ptr.add(packed);
                                        let norm = ((v - info.min) / (info.max - info.min)).clamp(0.0, 1.0) as f32;
                                        shared.pressure_bits.store(norm.to_bits(), Ordering::Relaxed);
                                        shared.is_eraser.store(info.is_eraser, Ordering::Relaxed);
                                        shared.last_event_ms.store(now_ms(), Ordering::Relaxed);
                                    }
                                } else if cookie.evtype == XI_RAW_BUTTON_RELEASE {
                                    shared.pressure_bits.store(0.0f32.to_bits(), Ordering::Relaxed);
                                }
                            }
                        }
                    }
                    x_free_event_data(dpy, cookie);
                }
            }
        }
    }
}
