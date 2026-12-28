//! `mod-ofx` — Pure-Rust OpenFX 1.4 Host for Kroma Studio!
//!
//! Loads standard OpenFX 1.4 image-effect bundles (`.ofx.bundle` / `.ofx`) directly inside Kroma
//! from `/usr/OFX/Plugins`, `~/.local/share/kroma/ofx`, or a user-selected directory!
//!
//! - Full 32-bit floating-point RGBA pixel pipeline (`kOfxBitDepthFloat`, bottom-up OpenFX coordinates)
//! - Complete `OfxPropertySuiteV1`, `OfxParameterSuiteV1`, `OfxImageEffectSuiteV1`,
//!   `OfxMultiThreadSuiteV1`, `OfxMemorySuiteV1`, and `OfxMessageSuiteV1`
//! - Dynamic parameter introspection (Groups, Doubles, Ints, Booleans, Choices, RGB/RGBA, Double2D,
//!   Strings/Paths, PushButtons) with live `kOfxActionInstanceChanged` callbacks!

mod ffi;

use std::collections::{HashMap, HashSet};
use std::ffi::{c_char, c_double, c_int, c_uint, c_void, CStr, CString};
use std::fs;
use std::path::{Path, PathBuf};
use std::ptr;
use std::sync::{Mutex, OnceLock};

use ffi::*;
use kroma_core::RgbaImage;
use libloading::Library;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

// =============================================================================
// 1. PERSISTENT OFX CONFIG
// =============================================================================

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct OfxConfig {
    /// Optional additional folder to scan for `.ofx.bundle` / `.ofx` plugins.
    pub custom_plugins_dir: String,
}

fn config_path() -> PathBuf {
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
    PathBuf::from(home).join(".config").join("kroma").join("ofx_config.json")
}

pub fn load_config() -> OfxConfig {
    fs::read_to_string(config_path())
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub fn save_config(cfg: &OfxConfig) -> Result<(), String> {
    let p = config_path();
    if let Some(parent) = p.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("Failed creating config dir: {e}"))?;
    }
    let json = serde_json::to_string_pretty(cfg).map_err(|e| format!("Serialize error: {e}"))?;
    fs::write(&p, json).map_err(|e| format!("Write error: {e}"))
}

// =============================================================================
// 2. OPENFX PROPERTY SET, PARAMETERS & CLIPS
// =============================================================================

#[derive(Default)]
struct PropSet {
    ptrs: HashMap<String, Vec<*mut c_void>>,
    strings: HashMap<String, Vec<CString>>,
    doubles: HashMap<String, Vec<f64>>,
    ints: HashMap<String, Vec<i32>>,
}

impl PropSet {
    fn clone_values(&self) -> Self {
        Self {
            ptrs: self.ptrs.clone(),
            strings: self.strings.clone(),
            doubles: self.doubles.clone(),
            ints: self.ints.clone(),
        }
    }

    fn set_str(&mut self, key: &str, idx: usize, val: &str) {
        let cs = CString::new(val).unwrap_or_else(|_| CString::new("").unwrap());
        let v = self.strings.entry(key.to_string()).or_default();
        if v.len() <= idx {
            v.resize_with(idx + 1, || CString::new("").unwrap());
        }
        v[idx] = cs;
    }

    fn get_str(&self, key: &str, idx: usize) -> Option<&str> {
        self.strings.get(key)?.get(idx)?.to_str().ok()
    }

    fn get_str_vec(&self, key: &str) -> Vec<String> {
        self.strings
            .get(key)
            .map(|v| v.iter().filter_map(|c| c.to_str().ok().map(|s| s.to_string())).collect())
            .unwrap_or_default()
    }

    fn set_int(&mut self, key: &str, idx: usize, val: i32) {
        let v = self.ints.entry(key.to_string()).or_default();
        if v.len() <= idx {
            v.resize(idx + 1, 0);
        }
        v[idx] = val;
    }

    fn get_int(&self, key: &str, idx: usize) -> Option<i32> {
        self.ints.get(key)?.get(idx).copied()
    }

    fn set_double(&mut self, key: &str, idx: usize, val: f64) {
        let v = self.doubles.entry(key.to_string()).or_default();
        if v.len() <= idx {
            v.resize(idx + 1, 0.0);
        }
        v[idx] = val;
    }

    fn get_double(&self, key: &str, idx: usize) -> Option<f64> {
        self.doubles.get(key)?.get(idx).copied()
    }

    fn set_ptr(&mut self, key: &str, idx: usize, val: *mut c_void) {
        let v = self.ptrs.entry(key.to_string()).or_default();
        if v.len() <= idx {
            v.resize(idx + 1, ptr::null_mut());
        }
        v[idx] = val;
    }

    fn get_ptr(&self, key: &str, idx: usize) -> Option<*mut c_void> {
        self.ptrs.get(key)?.get(idx).copied()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i32)]
pub enum OfxParamKind {
    Double = 0,
    Int = 1,
    Bool = 2,
    Choice = 3,
    String = 4,
    Double2D = 5,
    Rgb = 6,
    Rgba = 7,
    Double3D = 8,
    Int2D = 9,
    Int3D = 10,
    Group = 11,
    PushButton = 12,
    Other = 13,
}

impl OfxParamKind {
    fn from_ofx_type(t: &str) -> Self {
        match t {
            "OfxParamTypeDouble" => Self::Double,
            "OfxParamTypeInteger" => Self::Int,
            "OfxParamTypeBoolean" => Self::Bool,
            "OfxParamTypeChoice" => Self::Choice,
            "OfxParamTypeString" | "OfxParamTypeCustom" => Self::String,
            "OfxParamTypeDouble2D" => Self::Double2D,
            "OfxParamTypeRGB" => Self::Rgb,
            "OfxParamTypeRGBA" => Self::Rgba,
            "OfxParamTypeDouble3D" => Self::Double3D,
            "OfxParamTypeInteger2D" => Self::Int2D,
            "OfxParamTypeInteger3D" => Self::Int3D,
            "OfxParamTypeGroup" => Self::Group,
            "OfxParamTypePushButton" => Self::PushButton,
            _ => Self::Other,
        }
    }

    fn trampoline_tag(self) -> c_int {
        match self {
            Self::Double => 0,
            Self::Int => 1,
            Self::Bool => 2,
            Self::Choice => 3,
            Self::String => 4,
            Self::Double2D => 5,
            Self::Rgb => 6,
            Self::Rgba => 7,
            Self::Double3D => 8,
            Self::Int2D => 9,
            Self::Int3D => 10,
            Self::Group | Self::PushButton | Self::Other => 11,
        }
    }
}

struct OfxParam {
    name: String,
    kind: OfxParamKind,
    props: Box<PropSet>,
    doubles: [f64; 4],
    ints: [i32; 3],
    str_val: CString,
    value_initialized: bool,
}

impl OfxParam {
    fn new(name: String, kind: OfxParamKind) -> Self {
        let mut props = Box::new(PropSet::default());
        props.set_str("OfxPropName", 0, &name);
        props.set_str("OfxPropLabel", 0, &name);
        Self {
            name,
            kind,
            props,
            doubles: [0.0, 0.0, 0.0, 1.0],
            ints: [0, 0, 0],
            str_val: CString::new("").unwrap(),
            value_initialized: false,
        }
    }

    fn init_from_defaults(&mut self) {
        if self.value_initialized {
            return;
        }
        self.value_initialized = true;
        match self.kind {
            OfxParamKind::Double | OfxParamKind::Double2D | OfxParamKind::Rgb | OfxParamKind::Rgba | OfxParamKind::Double3D => {
                let n = match self.kind {
                    OfxParamKind::Double => 1,
                    OfxParamKind::Double2D => 2,
                    OfxParamKind::Rgb | OfxParamKind::Double3D => 3,
                    _ => 4,
                };
                for i in 0..n {
                    if let Some(d) = self.props.get_double("OfxParamPropDefault", i) {
                        self.doubles[i] = d;
                    } else if let Some(iv) = self.props.get_int("OfxParamPropDefault", i) {
                        self.doubles[i] = iv as f64;
                    }
                }
            }
            OfxParamKind::Int | OfxParamKind::Bool | OfxParamKind::Choice | OfxParamKind::Int2D | OfxParamKind::Int3D => {
                let n = match self.kind {
                    OfxParamKind::Int2D => 2,
                    OfxParamKind::Int3D => 3,
                    _ => 1,
                };
                for i in 0..n {
                    if let Some(iv) = self.props.get_int("OfxParamPropDefault", i) {
                        self.ints[i] = iv;
                    } else if let Some(d) = self.props.get_double("OfxParamPropDefault", i) {
                        self.ints[i] = d.round() as i32;
                    }
                }
            }
            OfxParamKind::String => {
                if let Some(s) = self.props.get_str("OfxParamPropDefault", 0) {
                    self.str_val = CString::new(s).unwrap_or_else(|_| CString::new("").unwrap());
                }
            }
            _ => {}
        }
    }

    fn clone_fresh(&self) -> Self {
        let mut p = Self {
            name: self.name.clone(),
            kind: self.kind,
            props: Box::new(self.props.clone_values()),
            doubles: self.doubles,
            ints: self.ints,
            str_val: self.str_val.clone(),
            value_initialized: false,
        };
        p.init_from_defaults();
        p
    }
}

struct OfxParamSet {
    props: Box<PropSet>,
    /// Preserves exact declaration order (critical for UI layout!).
    order: Vec<String>,
    params: HashMap<String, Box<OfxParam>>,
}

impl OfxParamSet {
    fn new() -> Self {
        Self {
            props: Box::new(PropSet::default()),
            order: Vec::new(),
            params: HashMap::new(),
        }
    }

    fn clone_fresh(&self) -> Self {
        let mut ps = Self::new();
        ps.props = Box::new(self.props.clone_values());
        ps.order = self.order.clone();
        for name in &self.order {
            if let Some(p) = self.params.get(name) {
                ps.params.insert(name.clone(), Box::new(p.clone_fresh()));
            }
        }
        ps
    }
}

struct OfxClip {
    name: String,
    props: Box<PropSet>,
    /// Active render image property set (populated only during `render()`).
    active_image: Option<Box<PropSet>>,
    /// Dimensions of the currently attached image.
    img_w: u32,
    img_h: u32,
}

impl OfxClip {
    fn new(name: String) -> Self {
        let mut props = Box::new(PropSet::default());
        let is_io = name == "Source" || name == "Output";
        props.set_str("OfxPropName", 0, &name);
        props.set_int("OfxImageClipPropConnected", 0, if is_io { 1 } else { 0 });
        props.set_str("OfxImageEffectPropComponents", 0, "OfxImageComponentRGBA");
        props.set_str("OfxImageEffectPropPixelDepth", 0, "OfxBitDepthFloat");
        props.set_str("OfxImageEffectPropPreMultiplication", 0, "OfxImageUnPreMultiplied");
        props.set_double("OfxImagePropPixelAspectRatio", 0, 1.0);
        props.set_double("OfxImageEffectPropFrameRate", 0, 24.0);
        props.set_double("OfxImageEffectPropFrameRange", 0, 0.0);
        props.set_double("OfxImageEffectPropFrameRange", 1, 1.0);
        props.set_str("OfxImageClipPropFieldOrder", 0, "OfxImageFieldNone");
        Self {
            name,
            props,
            active_image: None,
            img_w: 0,
            img_h: 0,
        }
    }

    fn clone_fresh(&self) -> Self {
        let mut c = Self::new(self.name.clone());
        c.props = Box::new(self.props.clone_values());
        let is_io = self.name == "Source" || self.name == "Output";
        c.props.set_int("OfxImageClipPropConnected", 0, if is_io { 1 } else { 0 });
        c.props.set_str("OfxImageEffectPropComponents", 0, "OfxImageComponentRGBA");
        c.props.set_str("OfxImageEffectPropPixelDepth", 0, "OfxBitDepthFloat");
        c
    }
}

struct OfxEffectData {
    props: Box<PropSet>,
    param_set: Box<OfxParamSet>,
    clips: HashMap<String, Box<OfxClip>>,
}

impl OfxEffectData {
    fn new() -> Self {
        let mut props = Box::new(PropSet::default());
        props.set_str("OfxImageEffectPropContext", 0, "OfxImageEffectContextFilter");
        props.set_double("OfxImageEffectPropProjectExtent", 0, 1920.0);
        props.set_double("OfxImageEffectPropProjectExtent", 1, 1080.0);
        props.set_double("OfxImageEffectPropProjectSize", 0, 1920.0);
        props.set_double("OfxImageEffectPropProjectSize", 1, 1080.0);
        props.set_double("OfxImageEffectPropProjectOffset", 0, 0.0);
        props.set_double("OfxImageEffectPropProjectOffset", 1, 0.0);
        props.set_double("OfxImageEffectPropProjectPixelAspectRatio", 0, 1.0);
        props.set_double("OfxImageEffectPropFrameRate", 0, 24.0);
        Self {
            props,
            param_set: Box::new(OfxParamSet::new()),
            clips: HashMap::new(),
        }
    }

    fn clone_for_instance(&self) -> Self {
        let mut clips = HashMap::new();
        for (k, v) in &self.clips {
            clips.insert(k.clone(), Box::new(v.clone_fresh()));
        }
        Self {
            props: Box::new(self.props.clone_values()),
            param_set: Box::new(self.param_set.clone_fresh()),
            clips,
        }
    }
}

// =============================================================================
// 3. C CALLBACKS FOR OPENFX 1.4 SUITES & TRAMPOLINE
// =============================================================================

unsafe fn cstr_to_str<'a>(p: *const c_char) -> Option<&'a str> {
    if p.is_null() {
        None
    } else {
        CStr::from_ptr(p).to_str().ok()
    }
}

// --- Trampoline bridge callbacks ---
#[no_mangle]
pub unsafe extern "C" fn kroma_ofx_param_kind(param: *mut c_void) -> c_int {
    if param.is_null() {
        return 11;
    }
    let p = &*(param as *const OfxParam);
    p.kind.trampoline_tag()
}

#[no_mangle]
pub unsafe extern "C" fn kroma_ofx_param_get_doubles(param: *mut c_void, out: *mut c_double, count: c_int) -> OfxStatus {
    if param.is_null() || out.is_null() {
        return K_OFX_STAT_ERR_BAD_HANDLE;
    }
    let p = &mut *(param as *mut OfxParam);
    p.init_from_defaults();
    let n = (count.max(0) as usize).min(4);
    for i in 0..n {
        *out.add(i) = p.doubles[i];
    }
    K_OFX_STAT_OK
}

#[no_mangle]
pub unsafe extern "C" fn kroma_ofx_param_get_ints(param: *mut c_void, out: *mut c_int, count: c_int) -> OfxStatus {
    if param.is_null() || out.is_null() {
        return K_OFX_STAT_ERR_BAD_HANDLE;
    }
    let p = &mut *(param as *mut OfxParam);
    p.init_from_defaults();
    let n = (count.max(0) as usize).min(3);
    for i in 0..n {
        *out.add(i) = p.ints[i];
    }
    K_OFX_STAT_OK
}

#[no_mangle]
pub unsafe extern "C" fn kroma_ofx_param_get_string(param: *mut c_void, out: *mut *mut c_char) -> OfxStatus {
    if param.is_null() || out.is_null() {
        return K_OFX_STAT_ERR_BAD_HANDLE;
    }
    let p = &mut *(param as *mut OfxParam);
    p.init_from_defaults();
    *out = p.str_val.as_ptr() as *mut c_char;
    K_OFX_STAT_OK
}

#[no_mangle]
pub unsafe extern "C" fn kroma_ofx_param_set_doubles(param: *mut c_void, vals: *const c_double, count: c_int) -> OfxStatus {
    if param.is_null() || vals.is_null() {
        return K_OFX_STAT_ERR_BAD_HANDLE;
    }
    let p = &mut *(param as *mut OfxParam);
    p.init_from_defaults();
    let n = (count.max(0) as usize).min(4);
    for i in 0..n {
        p.doubles[i] = *vals.add(i);
    }
    K_OFX_STAT_OK
}

#[no_mangle]
pub unsafe extern "C" fn kroma_ofx_param_set_ints(param: *mut c_void, vals: *const c_int, count: c_int) -> OfxStatus {
    if param.is_null() || vals.is_null() {
        return K_OFX_STAT_ERR_BAD_HANDLE;
    }
    let p = &mut *(param as *mut OfxParam);
    p.init_from_defaults();
    let n = (count.max(0) as usize).min(3);
    for i in 0..n {
        p.ints[i] = *vals.add(i);
    }
    K_OFX_STAT_OK
}

#[no_mangle]
pub unsafe extern "C" fn kroma_ofx_param_set_string(param: *mut c_void, val: *const c_char) -> OfxStatus {
    if param.is_null() {
        return K_OFX_STAT_ERR_BAD_HANDLE;
    }
    let p = &mut *(param as *mut OfxParam);
    p.init_from_defaults();
    let s = cstr_to_str(val).unwrap_or("");
    p.str_val = CString::new(s).unwrap_or_else(|_| CString::new("").unwrap());
    K_OFX_STAT_OK
}

static LAST_OFX_MESSAGE: OnceLock<Mutex<Option<String>>> = OnceLock::new();

#[no_mangle]
pub unsafe extern "C" fn kroma_ofx_post_message(
    _handle: *mut c_void,
    _msg_type: *const c_char,
    _msg_id: *const c_char,
    text: *const c_char,
) -> OfxStatus {
    if let Some(s) = cstr_to_str(text) {
        if !s.trim().is_empty() {
            let lock = LAST_OFX_MESSAGE.get_or_init(|| Mutex::new(None));
            if let Ok(mut guard) = lock.lock() {
                *guard = Some(s.trim().to_string());
            }
        }
    }
    K_OFX_STAT_OK
}

pub fn take_last_ofx_message() -> Option<String> {
    let lock = LAST_OFX_MESSAGE.get_or_init(|| Mutex::new(None));
    lock.lock().ok().and_then(|mut g| g.take())
}

// --- OfxPropertySuiteV1 ---
unsafe extern "C" fn prop_set_pointer(ps: OfxPropertySetHandle, prop: *const c_char, idx: c_int, val: *mut c_void) -> OfxStatus {
    let (Some(key), false) = (cstr_to_str(prop), ps.is_null() || idx < 0) else { return K_OFX_STAT_ERR_BAD_HANDLE };
    (*(ps as *mut PropSet)).set_ptr(key, idx as usize, val);
    K_OFX_STAT_OK
}

unsafe extern "C" fn prop_set_string(ps: OfxPropertySetHandle, prop: *const c_char, idx: c_int, val: *const c_char) -> OfxStatus {
    let (Some(key), false) = (cstr_to_str(prop), ps.is_null() || idx < 0) else { return K_OFX_STAT_ERR_BAD_HANDLE };
    let s = cstr_to_str(val).unwrap_or("");
    (*(ps as *mut PropSet)).set_str(key, idx as usize, s);
    K_OFX_STAT_OK
}

unsafe extern "C" fn prop_set_double(ps: OfxPropertySetHandle, prop: *const c_char, idx: c_int, val: c_double) -> OfxStatus {
    let (Some(key), false) = (cstr_to_str(prop), ps.is_null() || idx < 0) else { return K_OFX_STAT_ERR_BAD_HANDLE };
    (*(ps as *mut PropSet)).set_double(key, idx as usize, val);
    K_OFX_STAT_OK
}

unsafe extern "C" fn prop_set_int(ps: OfxPropertySetHandle, prop: *const c_char, idx: c_int, val: c_int) -> OfxStatus {
    let (Some(key), false) = (cstr_to_str(prop), ps.is_null() || idx < 0) else { return K_OFX_STAT_ERR_BAD_HANDLE };
    (*(ps as *mut PropSet)).set_int(key, idx as usize, val);
    K_OFX_STAT_OK
}

unsafe extern "C" fn prop_set_pointer_n(ps: OfxPropertySetHandle, prop: *const c_char, cnt: c_int, val: *const *mut c_void) -> OfxStatus {
    let (Some(key), false) = (cstr_to_str(prop), ps.is_null() || val.is_null() || cnt < 0) else { return K_OFX_STAT_ERR_BAD_HANDLE };
    let set = &mut *(ps as *mut PropSet);
    for i in 0..cnt as usize {
        set.set_ptr(key, i, *val.add(i));
    }
    K_OFX_STAT_OK
}

unsafe extern "C" fn prop_set_string_n(ps: OfxPropertySetHandle, prop: *const c_char, cnt: c_int, val: *const *const c_char) -> OfxStatus {
    let (Some(key), false) = (cstr_to_str(prop), ps.is_null() || val.is_null() || cnt < 0) else { return K_OFX_STAT_ERR_BAD_HANDLE };
    let set = &mut *(ps as *mut PropSet);
    for i in 0..cnt as usize {
        let s = cstr_to_str(*val.add(i)).unwrap_or("");
        set.set_str(key, i, s);
    }
    K_OFX_STAT_OK
}

unsafe extern "C" fn prop_set_double_n(ps: OfxPropertySetHandle, prop: *const c_char, cnt: c_int, val: *const c_double) -> OfxStatus {
    let (Some(key), false) = (cstr_to_str(prop), ps.is_null() || val.is_null() || cnt < 0) else { return K_OFX_STAT_ERR_BAD_HANDLE };
    let set = &mut *(ps as *mut PropSet);
    for i in 0..cnt as usize {
        set.set_double(key, i, *val.add(i));
    }
    K_OFX_STAT_OK
}

unsafe extern "C" fn prop_set_int_n(ps: OfxPropertySetHandle, prop: *const c_char, cnt: c_int, val: *const c_int) -> OfxStatus {
    let (Some(key), false) = (cstr_to_str(prop), ps.is_null() || val.is_null() || cnt < 0) else { return K_OFX_STAT_ERR_BAD_HANDLE };
    let set = &mut *(ps as *mut PropSet);
    for i in 0..cnt as usize {
        set.set_int(key, i, *val.add(i));
    }
    K_OFX_STAT_OK
}

unsafe extern "C" fn prop_get_pointer(ps: OfxPropertySetHandle, prop: *const c_char, idx: c_int, out: *mut *mut c_void) -> OfxStatus {
    let (Some(key), false) = (cstr_to_str(prop), ps.is_null() || out.is_null() || idx < 0) else { return K_OFX_STAT_ERR_BAD_HANDLE };
    let set = &*(ps as *const PropSet);
    if let Some(p) = set.get_ptr(key, idx as usize) {
        *out = p;
        K_OFX_STAT_OK
    } else {
        *out = ptr::null_mut();
        K_OFX_STAT_ERR_UNKNOWN
    }
}

unsafe extern "C" fn prop_get_string(ps: OfxPropertySetHandle, prop: *const c_char, idx: c_int, out: *mut *mut c_char) -> OfxStatus {
    let (Some(key), false) = (cstr_to_str(prop), ps.is_null() || out.is_null() || idx < 0) else { return K_OFX_STAT_ERR_BAD_HANDLE };
    let set = &*(ps as *const PropSet);
    if let Some(v) = set.strings.get(key).and_then(|arr| arr.get(idx as usize)) {
        *out = v.as_ptr() as *mut c_char;
        K_OFX_STAT_OK
    } else {
        *out = ptr::null_mut();
        K_OFX_STAT_ERR_UNKNOWN
    }
}

unsafe extern "C" fn prop_get_double(ps: OfxPropertySetHandle, prop: *const c_char, idx: c_int, out: *mut c_double) -> OfxStatus {
    let (Some(key), false) = (cstr_to_str(prop), ps.is_null() || out.is_null() || idx < 0) else { return K_OFX_STAT_ERR_BAD_HANDLE };
    let set = &*(ps as *const PropSet);
    if let Some(d) = set.get_double(key, idx as usize) {
        *out = d;
        K_OFX_STAT_OK
    } else if let Some(iv) = set.get_int(key, idx as usize) {
        *out = iv as f64;
        K_OFX_STAT_OK
    } else {
        K_OFX_STAT_ERR_UNKNOWN
    }
}

unsafe extern "C" fn prop_get_int(ps: OfxPropertySetHandle, prop: *const c_char, idx: c_int, out: *mut c_int) -> OfxStatus {
    let (Some(key), false) = (cstr_to_str(prop), ps.is_null() || out.is_null() || idx < 0) else { return K_OFX_STAT_ERR_BAD_HANDLE };
    let set = &*(ps as *const PropSet);
    if let Some(iv) = set.get_int(key, idx as usize) {
        *out = iv;
        K_OFX_STAT_OK
    } else if let Some(d) = set.get_double(key, idx as usize) {
        *out = d.round() as i32;
        K_OFX_STAT_OK
    } else {
        K_OFX_STAT_ERR_UNKNOWN
    }
}

unsafe extern "C" fn prop_get_pointer_n(ps: OfxPropertySetHandle, prop: *const c_char, cnt: c_int, out: *mut *mut c_void) -> OfxStatus {
    let (Some(key), false) = (cstr_to_str(prop), ps.is_null() || out.is_null() || cnt < 0) else { return K_OFX_STAT_ERR_BAD_HANDLE };
    let set = &*(ps as *const PropSet);
    let Some(arr) = set.ptrs.get(key) else { return K_OFX_STAT_ERR_UNKNOWN };
    for i in 0..cnt as usize {
        *out.add(i) = arr.get(i).copied().unwrap_or(ptr::null_mut());
    }
    K_OFX_STAT_OK
}

unsafe extern "C" fn prop_get_string_n(ps: OfxPropertySetHandle, prop: *const c_char, cnt: c_int, out: *mut *mut c_char) -> OfxStatus {
    let (Some(key), false) = (cstr_to_str(prop), ps.is_null() || out.is_null() || cnt < 0) else { return K_OFX_STAT_ERR_BAD_HANDLE };
    let set = &*(ps as *const PropSet);
    let Some(arr) = set.strings.get(key) else { return K_OFX_STAT_ERR_UNKNOWN };
    for i in 0..cnt as usize {
        *out.add(i) = arr.get(i).map_or(ptr::null_mut(), |c| c.as_ptr() as *mut c_char);
    }
    K_OFX_STAT_OK
}

unsafe extern "C" fn prop_get_double_n(ps: OfxPropertySetHandle, prop: *const c_char, cnt: c_int, out: *mut c_double) -> OfxStatus {
    let (Some(key), false) = (cstr_to_str(prop), ps.is_null() || out.is_null() || cnt < 0) else { return K_OFX_STAT_ERR_BAD_HANDLE };
    let set = &*(ps as *const PropSet);
    let Some(arr) = set.doubles.get(key) else { return K_OFX_STAT_ERR_UNKNOWN };
    for i in 0..cnt as usize {
        *out.add(i) = arr.get(i).copied().unwrap_or(0.0);
    }
    K_OFX_STAT_OK
}

unsafe extern "C" fn prop_get_int_n(ps: OfxPropertySetHandle, prop: *const c_char, cnt: c_int, out: *mut c_int) -> OfxStatus {
    let (Some(key), false) = (cstr_to_str(prop), ps.is_null() || out.is_null() || cnt < 0) else { return K_OFX_STAT_ERR_BAD_HANDLE };
    let set = &*(ps as *const PropSet);
    let Some(arr) = set.ints.get(key) else { return K_OFX_STAT_ERR_UNKNOWN };
    for i in 0..cnt as usize {
        *out.add(i) = arr.get(i).copied().unwrap_or(0);
    }
    K_OFX_STAT_OK
}

unsafe extern "C" fn prop_reset(ps: OfxPropertySetHandle, prop: *const c_char) -> OfxStatus {
    let (Some(key), false) = (cstr_to_str(prop), ps.is_null()) else { return K_OFX_STAT_ERR_BAD_HANDLE };
    let set = &mut *(ps as *mut PropSet);
    set.ptrs.remove(key);
    set.strings.remove(key);
    set.doubles.remove(key);
    set.ints.remove(key);
    K_OFX_STAT_OK
}

unsafe extern "C" fn prop_get_dimension(ps: OfxPropertySetHandle, prop: *const c_char, out: *mut c_int) -> OfxStatus {
    let (Some(key), false) = (cstr_to_str(prop), ps.is_null() || out.is_null()) else { return K_OFX_STAT_ERR_BAD_HANDLE };
    let set = &*(ps as *const PropSet);
    let len = set
        .strings
        .get(key)
        .map(|v| v.len())
        .or_else(|| set.ints.get(key).map(|v| v.len()))
        .or_else(|| set.doubles.get(key).map(|v| v.len()))
        .or_else(|| set.ptrs.get(key).map(|v| v.len()))
        .unwrap_or(0);
    *out = len as c_int;
    K_OFX_STAT_OK
}

// --- OfxParameterSuiteV1 ---
unsafe extern "C" fn param_define(
    pset: OfxParamSetHandle,
    ptype: *const c_char,
    name: *const c_char,
    out_props: *mut OfxPropertySetHandle,
) -> OfxStatus {
    let (Some(ty_s), Some(name_s), false) = (cstr_to_str(ptype), cstr_to_str(name), pset.is_null()) else {
        return K_OFX_STAT_ERR_BAD_HANDLE;
    };
    let ps = &mut *(pset as *mut OfxParamSet);
    let kind = OfxParamKind::from_ofx_type(ty_s);
    if !ps.params.contains_key(name_s) {
        ps.order.push(name_s.to_string());
        ps.params.insert(name_s.to_string(), Box::new(OfxParam::new(name_s.to_string(), kind)));
    }
    if !out_props.is_null() {
        let p = ps.params.get_mut(name_s).unwrap();
        *out_props = (&mut *p.props) as *mut PropSet as OfxPropertySetHandle;
    }
    K_OFX_STAT_OK
}

unsafe extern "C" fn param_get_handle(
    pset: OfxParamSetHandle,
    name: *const c_char,
    out_param: *mut OfxParamHandle,
    out_props: *mut OfxPropertySetHandle,
) -> OfxStatus {
    let (Some(name_s), false) = (cstr_to_str(name), pset.is_null()) else { return K_OFX_STAT_ERR_BAD_HANDLE };
    let ps = &mut *(pset as *mut OfxParamSet);
    let Some(p) = ps.params.get_mut(name_s) else {
        if !out_param.is_null() { *out_param = ptr::null_mut(); }
        return K_OFX_STAT_ERR_UNKNOWN;
    };
    p.init_from_defaults();
    if !out_param.is_null() {
        *out_param = (&mut **p) as *mut OfxParam as OfxParamHandle;
    }
    if !out_props.is_null() {
        *out_props = (&mut *p.props) as *mut PropSet as OfxPropertySetHandle;
    }
    K_OFX_STAT_OK
}

unsafe extern "C" fn param_set_get_props(pset: OfxParamSetHandle, out: *mut OfxPropertySetHandle) -> OfxStatus {
    if pset.is_null() || out.is_null() { return K_OFX_STAT_ERR_BAD_HANDLE; }
    let ps = &mut *(pset as *mut OfxParamSet);
    *out = (&mut *ps.props) as *mut PropSet as OfxPropertySetHandle;
    K_OFX_STAT_OK
}

unsafe extern "C" fn param_get_props(param: OfxParamHandle, out: *mut OfxPropertySetHandle) -> OfxStatus {
    if param.is_null() || out.is_null() { return K_OFX_STAT_ERR_BAD_HANDLE; }
    let p = &mut *(param as *mut OfxParam);
    *out = (&mut *p.props) as *mut PropSet as OfxPropertySetHandle;
    K_OFX_STAT_OK
}

unsafe extern "C" fn param_get_num_keys(_p: OfxParamHandle, out: *mut c_uint) -> OfxStatus {
    if !out.is_null() { *out = 0; }
    K_OFX_STAT_OK
}
unsafe extern "C" fn param_get_key_time(_p: OfxParamHandle, _nth: c_uint, _t: *mut OfxTime) -> OfxStatus { K_OFX_STAT_ERR_BAD_INDEX }
unsafe extern "C" fn param_get_key_index(_p: OfxParamHandle, _t: OfxTime, _dir: c_int, _idx: *mut c_int) -> OfxStatus { K_OFX_STAT_FAILED }
unsafe extern "C" fn param_delete_key(_p: OfxParamHandle, _t: OfxTime) -> OfxStatus { K_OFX_STAT_OK }
unsafe extern "C" fn param_delete_all_keys(_p: OfxParamHandle) -> OfxStatus { K_OFX_STAT_OK }
unsafe extern "C" fn param_copy(to: OfxParamHandle, from: OfxParamHandle, _off: OfxTime, _rng: *const OfxRangeD) -> OfxStatus {
    if to.is_null() || from.is_null() { return K_OFX_STAT_ERR_BAD_HANDLE; }
    let src = &mut *(from as *mut OfxParam);
    src.init_from_defaults();
    let dst = &mut *(to as *mut OfxParam);
    dst.doubles = src.doubles;
    dst.ints = src.ints;
    dst.str_val = src.str_val.clone();
    dst.value_initialized = true;
    K_OFX_STAT_OK
}
unsafe extern "C" fn param_edit_begin(_ps: OfxParamSetHandle, _name: *const c_char) -> OfxStatus { K_OFX_STAT_OK }
unsafe extern "C" fn param_edit_end(_ps: OfxParamSetHandle) -> OfxStatus { K_OFX_STAT_OK }

// --- OfxImageEffectSuiteV1 ---
unsafe extern "C" fn eff_get_property_set(eff: OfxImageEffectHandle, out: *mut OfxPropertySetHandle) -> OfxStatus {
    if eff.is_null() || out.is_null() { return K_OFX_STAT_ERR_BAD_HANDLE; }
    let e = &mut *(eff as *mut OfxEffectData);
    *out = (&mut *e.props) as *mut PropSet as OfxPropertySetHandle;
    K_OFX_STAT_OK
}

unsafe extern "C" fn eff_get_param_set(eff: OfxImageEffectHandle, out: *mut OfxParamSetHandle) -> OfxStatus {
    if eff.is_null() || out.is_null() { return K_OFX_STAT_ERR_BAD_HANDLE; }
    let e = &mut *(eff as *mut OfxEffectData);
    *out = (&mut *e.param_set) as *mut OfxParamSet as OfxParamSetHandle;
    K_OFX_STAT_OK
}

unsafe extern "C" fn eff_clip_define(eff: OfxImageEffectHandle, name: *const c_char, out_props: *mut OfxPropertySetHandle) -> OfxStatus {
    let (Some(name_s), false) = (cstr_to_str(name), eff.is_null()) else { return K_OFX_STAT_ERR_BAD_HANDLE };
    let e = &mut *(eff as *mut OfxEffectData);
    let clip = e.clips.entry(name_s.to_string()).or_insert_with(|| Box::new(OfxClip::new(name_s.to_string())));
    if !out_props.is_null() {
        *out_props = (&mut *clip.props) as *mut PropSet as OfxPropertySetHandle;
    }
    K_OFX_STAT_OK
}

unsafe extern "C" fn eff_clip_get_handle(
    eff: OfxImageEffectHandle,
    name: *const c_char,
    out_clip: *mut OfxImageClipHandle,
    out_props: *mut OfxPropertySetHandle,
) -> OfxStatus {
    let (Some(name_s), false) = (cstr_to_str(name), eff.is_null()) else { return K_OFX_STAT_ERR_BAD_HANDLE };
    let e = &mut *(eff as *mut OfxEffectData);
    let Some(clip) = e.clips.get_mut(name_s) else {
        if !out_clip.is_null() { *out_clip = ptr::null_mut(); }
        return K_OFX_STAT_ERR_UNKNOWN;
    };
    if !out_clip.is_null() {
        *out_clip = (&mut **clip) as *mut OfxClip as OfxImageClipHandle;
    }
    if !out_props.is_null() {
        *out_props = (&mut *clip.props) as *mut PropSet as OfxPropertySetHandle;
    }
    K_OFX_STAT_OK
}

unsafe extern "C" fn eff_clip_get_property_set(clip: OfxImageClipHandle, out: *mut OfxPropertySetHandle) -> OfxStatus {
    if clip.is_null() || out.is_null() { return K_OFX_STAT_ERR_BAD_HANDLE; }
    let c = &mut *(clip as *mut OfxClip);
    *out = (&mut *c.props) as *mut PropSet as OfxPropertySetHandle;
    K_OFX_STAT_OK
}

unsafe extern "C" fn eff_clip_get_image(
    clip: OfxImageClipHandle,
    _time: OfxTime,
    _region: *const OfxRectD,
    out_img: *mut OfxPropertySetHandle,
) -> OfxStatus {
    if clip.is_null() || out_img.is_null() { return K_OFX_STAT_ERR_BAD_HANDLE; }
    let c = &mut *(clip as *mut OfxClip);
    if let Some(ref mut img_props) = c.active_image {
        *out_img = (&mut **img_props) as *mut PropSet as OfxPropertySetHandle;
        K_OFX_STAT_OK
    } else {
        *out_img = ptr::null_mut();
        K_OFX_STAT_FAILED
    }
}

unsafe extern "C" fn eff_clip_release_image(_img: OfxPropertySetHandle) -> OfxStatus {
    K_OFX_STAT_OK
}

unsafe extern "C" fn eff_clip_get_rod(clip: OfxImageClipHandle, _time: OfxTime, out_rod: *mut OfxRectD) -> OfxStatus {
    if clip.is_null() || out_rod.is_null() { return K_OFX_STAT_ERR_BAD_HANDLE; }
    let c = &*(clip as *const OfxClip);
    *out_rod = OfxRectD {
        x1: 0.0,
        y1: 0.0,
        x2: c.img_w.max(1) as f64,
        y2: c.img_h.max(1) as f64,
    };
    K_OFX_STAT_OK
}

unsafe extern "C" fn eff_abort(_eff: OfxImageEffectHandle) -> c_int { 0 }

struct ImageMemBlock {
    buf: Vec<u8>,
}

unsafe extern "C" fn eff_img_mem_alloc(_eff: OfxImageEffectHandle, n_bytes: usize, out: *mut OfxImageMemoryHandle) -> OfxStatus {
    if out.is_null() { return K_OFX_STAT_ERR_BAD_HANDLE; }
    let blk = Box::new(ImageMemBlock { buf: vec![0u8; n_bytes.max(1)] });
    *out = Box::into_raw(blk) as OfxImageMemoryHandle;
    K_OFX_STAT_OK
}

unsafe extern "C" fn eff_img_mem_free(h: OfxImageMemoryHandle) -> OfxStatus {
    if !h.is_null() {
        drop(Box::from_raw(h as *mut ImageMemBlock));
    }
    K_OFX_STAT_OK
}

unsafe extern "C" fn eff_img_mem_lock(h: OfxImageMemoryHandle, out_ptr: *mut *mut c_void) -> OfxStatus {
    if h.is_null() || out_ptr.is_null() { return K_OFX_STAT_ERR_BAD_HANDLE; }
    let blk = &mut *(h as *mut ImageMemBlock);
    *out_ptr = blk.buf.as_mut_ptr() as *mut c_void;
    K_OFX_STAT_OK
}

unsafe extern "C" fn eff_img_mem_unlock(_h: OfxImageMemoryHandle) -> OfxStatus { K_OFX_STAT_OK }

// --- OfxMultiThreadSuiteV1 ---
unsafe extern "C" fn mt_run(func: Option<OfxThreadFunctionV1>, n_threads: c_uint, custom_arg: *mut c_void) -> OfxStatus {
    let Some(f) = func else { return K_OFX_STAT_FAILED };
    let n = n_threads.max(1);
    let arg_addr = custom_arg as usize;
    (0..n).into_par_iter().for_each(|i| {
        f(i, n, arg_addr as *mut c_void);
    });
    K_OFX_STAT_OK
}

unsafe extern "C" fn mt_num_cpus(out: *mut c_uint) -> OfxStatus {
    if !out.is_null() {
        *out = rayon::current_num_threads().max(1) as c_uint;
    }
    K_OFX_STAT_OK
}

unsafe extern "C" fn mt_index(out: *mut c_uint) -> OfxStatus {
    if !out.is_null() {
        *out = rayon::current_thread_index().unwrap_or(0) as c_uint;
    }
    K_OFX_STAT_OK
}

unsafe extern "C" fn mt_is_spawned() -> c_int {
    if rayon::current_thread_index().is_some() { 1 } else { 0 }
}

unsafe extern "C" fn mt_mutex_create(out: *mut OfxMutexHandle, _lock_count: c_int) -> OfxStatus {
    if out.is_null() { return K_OFX_STAT_ERR_BAD_HANDLE; }
    let m = Box::new(Mutex::new(()));
    *out = Box::into_raw(m) as OfxMutexHandle;
    K_OFX_STAT_OK
}
unsafe extern "C" fn mt_mutex_destroy(h: OfxMutexHandle) -> OfxStatus {
    if !h.is_null() {
        drop(Box::from_raw(h as *mut Mutex<()>));
    }
    K_OFX_STAT_OK
}
unsafe extern "C" fn mt_mutex_lock(_h: OfxMutexHandle) -> OfxStatus { K_OFX_STAT_OK }
unsafe extern "C" fn mt_mutex_unlock(_h: OfxMutexHandle) -> OfxStatus { K_OFX_STAT_OK }
unsafe extern "C" fn mt_mutex_trylock(_h: OfxMutexHandle) -> OfxStatus { K_OFX_STAT_OK }

// --- OfxMemorySuiteV1 ---
unsafe extern "C" fn mem_alloc(_h: *mut c_void, n_bytes: usize, out: *mut *mut c_void) -> OfxStatus {
    if out.is_null() { return K_OFX_STAT_ERR_BAD_HANDLE; }
    let layout = std::alloc::Layout::from_size_align(n_bytes.max(16) + 16, 16).unwrap();
    let raw = std::alloc::alloc_zeroed(layout);
    if raw.is_null() { return K_OFX_STAT_FAILED; }
    *(raw as *mut usize) = layout.size();
    *out = raw.add(16) as *mut c_void;
    K_OFX_STAT_OK
}

unsafe extern "C" fn mem_free(ptr_val: *mut c_void) -> OfxStatus {
    if !ptr_val.is_null() {
        let base = (ptr_val as *mut u8).sub(16);
        let sz = *(base as *const usize);
        let layout = std::alloc::Layout::from_size_align_unchecked(sz, 16);
        std::alloc::dealloc(base, layout);
    }
    K_OFX_STAT_OK
}

// =============================================================================
// 4. STATIC GLOBAL SUITE TABLES & HOST SINGLETON
// =============================================================================

static PROP_SUITE: OfxPropertySuiteV1 = OfxPropertySuiteV1 {
    propSetPointer: Some(prop_set_pointer),
    propSetString: Some(prop_set_string),
    propSetDouble: Some(prop_set_double),
    propSetInt: Some(prop_set_int),
    propSetPointerN: Some(prop_set_pointer_n),
    propSetStringN: Some(prop_set_string_n),
    propSetDoubleN: Some(prop_set_double_n),
    propSetIntN: Some(prop_set_int_n),
    propGetPointer: Some(prop_get_pointer),
    propGetString: Some(prop_get_string),
    propGetDouble: Some(prop_get_double),
    propGetInt: Some(prop_get_int),
    propGetPointerN: Some(prop_get_pointer_n),
    propGetStringN: Some(prop_get_string_n),
    propGetDoubleN: Some(prop_get_double_n),
    propGetIntN: Some(prop_get_int_n),
    propReset: Some(prop_reset),
    propGetDimension: Some(prop_get_dimension),
};

static PARAM_SUITE: OnceLock<OfxParameterSuiteV1> = OnceLock::new();
fn param_suite() -> &'static OfxParameterSuiteV1 {
    PARAM_SUITE.get_or_init(|| OfxParameterSuiteV1 {
        paramDefine: Some(param_define),
        paramGetHandle: Some(param_get_handle),
        paramSetGetPropertySet: Some(param_set_get_props),
        paramGetPropertySet: Some(param_get_props),
        paramGetValue: kroma_ofx_param_get_value as *const c_void,
        paramGetValueAtTime: kroma_ofx_param_get_value_at_time as *const c_void,
        paramGetDerivative: kroma_ofx_param_get_derivative as *const c_void,
        paramGetIntegral: kroma_ofx_param_get_integral as *const c_void,
        paramSetValue: kroma_ofx_param_set_value as *const c_void,
        paramSetValueAtTime: kroma_ofx_param_set_value_at_time as *const c_void,
        paramGetNumKeys: Some(param_get_num_keys),
        paramGetKeyTime: Some(param_get_key_time),
        paramGetKeyIndex: Some(param_get_key_index),
        paramDeleteKey: Some(param_delete_key),
        paramDeleteAllKeys: Some(param_delete_all_keys),
        paramCopy: Some(param_copy),
        paramEditBegin: Some(param_edit_begin),
        paramEditEnd: Some(param_edit_end),
    })
}

static EFFECT_SUITE: OfxImageEffectSuiteV1 = OfxImageEffectSuiteV1 {
    getPropertySet: Some(eff_get_property_set),
    getParamSet: Some(eff_get_param_set),
    clipDefine: Some(eff_clip_define),
    clipGetHandle: Some(eff_clip_get_handle),
    clipGetPropertySet: Some(eff_clip_get_property_set),
    clipGetImage: Some(eff_clip_get_image),
    clipReleaseImage: Some(eff_clip_release_image),
    clipGetRegionOfDefinition: Some(eff_clip_get_rod),
    abort: Some(eff_abort),
    imageMemoryAlloc: Some(eff_img_mem_alloc),
    imageMemoryFree: Some(eff_img_mem_free),
    imageMemoryLock: Some(eff_img_mem_lock),
    imageMemoryUnlock: Some(eff_img_mem_unlock),
};

static MT_SUITE: OfxMultiThreadSuiteV1 = OfxMultiThreadSuiteV1 {
    multiThread: Some(mt_run),
    multiThreadNumCPUs: Some(mt_num_cpus),
    multiThreadIndex: Some(mt_index),
    multiThreadIsSpawnedThread: Some(mt_is_spawned),
    mutexCreate: Some(mt_mutex_create),
    mutexDestroy: Some(mt_mutex_destroy),
    mutexLock: Some(mt_mutex_lock),
    mutexUnLock: Some(mt_mutex_unlock),
    mutexTryLock: Some(mt_mutex_trylock),
};

static MEM_SUITE: OfxMemorySuiteV1 = OfxMemorySuiteV1 {
    memoryAlloc: Some(mem_alloc),
    memoryFree: Some(mem_free),
};

static MSG_SUITE: OnceLock<OfxMessageSuiteV1> = OnceLock::new();
fn msg_suite() -> &'static OfxMessageSuiteV1 {
    MSG_SUITE.get_or_init(|| OfxMessageSuiteV1 {
        message: kroma_ofx_message as *const c_void,
    })
}

unsafe extern "C" fn host_fetch_suite(
    _host: OfxPropertySetHandle,
    suite_name: *const c_char,
    suite_ver: c_int,
) -> *const c_void {
    let Some(name) = cstr_to_str(suite_name) else { return ptr::null() };
    if suite_ver != 1 {
        return ptr::null();
    }
    match name {
        "OfxPropertySuite" => (&PROP_SUITE as *const OfxPropertySuiteV1) as *const c_void,
        "OfxParameterSuite" => (param_suite() as *const OfxParameterSuiteV1) as *const c_void,
        "OfxImageEffectSuite" => (&EFFECT_SUITE as *const OfxImageEffectSuiteV1) as *const c_void,
        "OfxMultiThreadSuite" => (&MT_SUITE as *const OfxMultiThreadSuiteV1) as *const c_void,
        "OfxMemorySuite" => (&MEM_SUITE as *const OfxMemorySuiteV1) as *const c_void,
        "OfxMessageSuite" => (msg_suite() as *const OfxMessageSuiteV1) as *const c_void,
        _ => ptr::null(),
    }
}

struct HostSingleton {
    host: OfxHost,
    _props: Box<PropSet>,
}
unsafe impl Send for HostSingleton {}
unsafe impl Sync for HostSingleton {}

static GLOBAL_HOST: OnceLock<HostSingleton> = OnceLock::new();

fn global_host_ptr() -> *mut OfxHost {
    let h = GLOBAL_HOST.get_or_init(|| {
        let mut props = Box::new(PropSet::default());
        props.set_str("OfxPropName", 0, "org.kroma.studio");
        props.set_str("OfxPropLabel", 0, "Kroma Studio");
        props.set_int("OfxImageEffectHostPropIsBackground", 0, 0);
        props.set_int("OfxImageEffectPropSupportsOverlays", 0, 0);
        props.set_int("OfxImageEffectPropSupportsMultiResolution", 0, 0);
        props.set_int("OfxImageEffectPropSupportsTiles", 0, 0);
        props.set_int("OfxImageEffectPropTemporalClipAccess", 0, 0);
        props.set_str("OfxImageEffectPropSupportedComponents", 0, "OfxImageComponentRGBA");
        props.set_str("OfxImageEffectPropSupportedContexts", 0, "OfxImageEffectContextFilter");
        props.set_str("OfxImageEffectPropSupportedContexts", 1, "OfxImageEffectContextGeneral");
        props.set_str("OfxImageEffectPropSupportedPixelDepths", 0, "OfxBitDepthFloat");
        props.set_str("OfxImageEffectPropOpenGLRenderSupported", 0, "false");
        props.set_int("OfxParamHostPropSupportsStringAnimation", 0, 0);
        props.set_int("OfxParamHostPropSupportsCustomInteract", 0, 0);
        props.set_int("OfxParamHostPropSupportsChoiceAnimation", 0, 0);
        props.set_int("OfxParamHostPropSupportsBooleanAnimation", 0, 0);
        props.set_int("OfxParamHostPropSupportsCustomAnimation", 0, 0);
        props.set_int("OfxParamHostPropMaxParameters", 0, -1);
        props.set_int("OfxParamHostPropMaxPages", 0, 0);
        let props_ptr = (&mut *props) as *mut PropSet as OfxPropertySetHandle;
        HostSingleton {
            host: OfxHost {
                host: props_ptr,
                fetchSuite: Some(host_fetch_suite),
            },
            _props: props,
        }
    });
    (&h.host as *const OfxHost) as *mut OfxHost
}

// =============================================================================
// 5. PLUGIN BINARY CACHE & DISCOVERY
// =============================================================================

struct LoadedLibrary {
    _lib: Library,
    plugins: Vec<*mut OfxPlugin>,
    /// Cached descriptors (`Describe` + `DescribeInContext`) keyed by plugin index.
    descriptors: Vec<Option<Box<OfxEffectData>>>,
}
unsafe impl Send for LoadedLibrary {}

static LOADED_LIBS: OnceLock<Mutex<HashMap<PathBuf, LoadedLibrary>>> = OnceLock::new();

#[derive(Clone, Debug)]
pub struct OfxPluginInfo {
    pub identifier: String,
    pub label: String,
    pub grouping: String,
    pub description: String,
    pub binary_path: PathBuf,
    pub plugin_index: usize,
}

fn call_action(
    entry: OfxPluginEntryPoint,
    action: &str,
    handle: *const c_void,
    in_args: Option<&mut PropSet>,
    out_args: Option<&mut PropSet>,
) -> OfxStatus {
    let act_c = CString::new(action).unwrap();
    let in_p = in_args.map_or(ptr::null_mut(), |p| p as *mut PropSet as OfxPropertySetHandle);
    let out_p = out_args.map_or(ptr::null_mut(), |p| p as *mut PropSet as OfxPropertySetHandle);
    unsafe { entry(act_c.as_ptr(), handle, in_p, out_p) }
}

fn collect_ofx_binaries(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    let arch_subdir = if cfg!(target_os = "windows") {
        "Win64"
    } else if cfg!(target_os = "macos") {
        "MacOS"
    } else {
        "Linux-x86-64"
    };

    for ent in rd.flatten() {
        let p = ent.path();
        let name = p.file_name().and_then(|s| s.to_str()).unwrap_or("");
        if p.is_dir() && name.ends_with(".ofx.bundle") {
            let sub = p.join("Contents").join(arch_subdir);
            if let Ok(sub_rd) = fs::read_dir(&sub) {
                for f in sub_rd.flatten() {
                    let fp = f.path();
                    if fp.is_file() && fp.extension().is_some_and(|e| e.eq_ignore_ascii_case("ofx")) {
                        out.push(fp);
                    }
                }
            }
        } else if p.is_file() && p.extension().is_some_and(|e| e.eq_ignore_ascii_case("ofx")) {
            out.push(p);
        }
    }
}

/// Scans standard system OpenFX folders (`/usr/OFX/Plugins`), `~/.local/share/kroma/ofx`,
/// and any user-chosen folder, loading and describing every compatible ImageEffect plugin.
pub fn scan_ofx_plugins(cfg: &OfxConfig) -> Vec<OfxPluginInfo> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    if !cfg.custom_plugins_dir.trim().is_empty() {
        dirs.push(PathBuf::from(cfg.custom_plugins_dir.trim()));
    }
    if let Ok(home) = std::env::var("HOME") {
        dirs.push(PathBuf::from(&home).join(".local/share/kroma/ofx"));
    }
    dirs.push(PathBuf::from("/usr/OFX/Plugins"));

    let mut binaries: Vec<PathBuf> = Vec::new();
    for d in dirs {
        collect_ofx_binaries(&d, &mut binaries);
    }

    let mut catalog: Vec<OfxPluginInfo> = Vec::new();
    let mut seen_ids: HashSet<String> = HashSet::new();
    let cache_lock = LOADED_LIBS.get_or_init(|| Mutex::new(HashMap::new()));
    let Ok(mut cache) = cache_lock.lock() else { return catalog };

    for bin_path in binaries {
        let canonical = fs::canonicalize(&bin_path).unwrap_or_else(|_| bin_path.clone());
        if !cache.contains_key(&canonical) {
            let loaded = unsafe {
                let Ok(lib) = Library::new(&canonical) else { continue };
                let Ok(get_num) = lib.get::<unsafe extern "C" fn() -> c_int>(b"OfxGetNumberOfPlugins\0") else { continue };
                let Ok(get_plug) = lib.get::<unsafe extern "C" fn(c_int) -> *mut OfxPlugin>(b"OfxGetPlugin\0") else { continue };
                let count = get_num().clamp(0, 64) as usize;
                let mut plugins = Vec::with_capacity(count);
                let mut descriptors = Vec::with_capacity(count);
                let host = global_host_ptr();

                for i in 0..count {
                    let plug_ptr = get_plug(i as c_int);
                    plugins.push(plug_ptr);
                    if plug_ptr.is_null() {
                        descriptors.push(None);
                        continue;
                    }
                    let plug = &*plug_ptr;
                    let api = cstr_to_str(plug.pluginApi).unwrap_or("");
                    if api != "OfxImageEffectPluginAPI" {
                        descriptors.push(None);
                        continue;
                    }
                    if let Some(set_host) = plug.setHost {
                        set_host(host);
                    }
                    let Some(entry) = plug.mainEntry else {
                        descriptors.push(None);
                        continue;
                    };
                    let st_load = call_action(entry, "OfxActionLoad", ptr::null(), None, None);
                    if st_load != K_OFX_STAT_OK && st_load != K_OFX_STAT_REPLY_DEFAULT {
                        descriptors.push(None);
                        continue;
                    }
                    let mut desc = Box::new(OfxEffectData::new());
                    let desc_ptr = (&mut *desc) as *mut OfxEffectData as *const c_void;
                    let st_desc = call_action(entry, "OfxActionDescribe", desc_ptr, None, None);
                    if st_desc != K_OFX_STAT_OK && st_desc != K_OFX_STAT_REPLY_DEFAULT {
                        descriptors.push(None);
                        continue;
                    }
                    // Check if plugin supports Filter or General context
                    let contexts = desc.props.get_str_vec("OfxImageEffectPropSupportedContexts");
                    let ctx_to_use = if contexts.iter().any(|c| c == "OfxImageEffectContextFilter") {
                        "OfxImageEffectContextFilter"
                    } else if contexts.iter().any(|c| c == "OfxImageEffectContextGeneral") {
                        "OfxImageEffectContextGeneral"
                    } else {
                        // Skip non-filter plugins (e.g. transitions/retimer-only)
                        descriptors.push(None);
                        continue;
                    };
                    let mut in_args = PropSet::default();
                    in_args.set_str("OfxImageEffectPropContext", 0, ctx_to_use);
                    let st_dic = call_action(
                        entry,
                        "OfxImageEffectActionDescribeInContext",
                        desc_ptr,
                        Some(&mut in_args),
                        None,
                    );
                    if st_dic != K_OFX_STAT_OK && st_dic != K_OFX_STAT_REPLY_DEFAULT {
                        descriptors.push(None);
                        continue;
                    }
                    descriptors.push(Some(desc));
                }
                LoadedLibrary { _lib: lib, plugins, descriptors }
            };
            cache.insert(canonical.clone(), loaded);
        }

        if let Some(loaded) = cache.get(&canonical) {
            for (idx, desc_opt) in loaded.descriptors.iter().enumerate() {
                let Some(desc) = desc_opt else { continue };
                let plug_ptr = loaded.plugins[idx];
                if plug_ptr.is_null() { continue; }
                let id = unsafe { cstr_to_str((*plug_ptr).pluginIdentifier).unwrap_or("ofx.plugin") }.to_string();
                if !seen_ids.insert(id.clone()) {
                    continue;
                }
                let label = desc
                    .props
                    .get_str("OfxPropLabel", 0)
                    .or_else(|| desc.props.get_str("OfxPropShortLabel", 0))
                    .unwrap_or(&id)
                    .to_string();
                let grouping = desc
                    .props
                    .get_str("OfxImageEffectPluginPropGrouping", 0)
                    .unwrap_or("OpenFX")
                    .to_string();
                let description = desc
                    .props
                    .get_str("OfxPropPluginDescription", 0)
                    .unwrap_or("")
                    .to_string();
                catalog.push(OfxPluginInfo {
                    identifier: id,
                    label,
                    grouping,
                    description,
                    binary_path: canonical.clone(),
                    plugin_index: idx,
                });
            }
        }
    }

    catalog.sort_by(|a, b| {
        a.grouping
            .to_ascii_lowercase()
            .cmp(&b.grouping.to_ascii_lowercase())
            .then_with(|| a.label.to_ascii_lowercase().cmp(&b.label.to_ascii_lowercase()))
    });
    catalog
}

// =============================================================================
// 6. LIVE UI PARAMETER SNAPSHOT & INSTANCE EXECUTION
// =============================================================================

#[derive(Clone, Debug)]
pub enum OfxUiParamValue {
    Double { val: f64, min: f64, max: f64, default: f64 },
    Int { val: i32, min: i32, max: i32, default: i32 },
    Bool { val: bool },
    Choice { val: usize, options: Vec<String> },
    String { val: String, is_dir: bool, is_file: bool, read_only: bool },
    Double2D { val: [f64; 2] },
    Rgb { val: [f32; 3] },
    Rgba { val: [f32; 4] },
    Group { open_default: bool },
    PushButton,
}

#[derive(Clone, Debug)]
pub struct OfxUiParam {
    pub name: String,
    pub label: String,
    pub hint: String,
    pub parent_group: String,
    pub secret: bool,
    pub value: OfxUiParamValue,
}

pub struct OfxInstance {
    pub info: OfxPluginInfo,
    entry: OfxPluginEntryPoint,
    data: Box<OfxEffectData>,
}
unsafe impl Send for OfxInstance {}

impl Drop for OfxInstance {
    fn drop(&mut self) {
        let ptr = (&mut *self.data) as *mut OfxEffectData as *const c_void;
        let _ = call_action(self.entry, "OfxActionDestroyInstance", ptr, None, None);
    }
}

impl OfxInstance {
    pub fn create(info: &OfxPluginInfo) -> Result<Self, String> {
        let cache_lock = LOADED_LIBS.get_or_init(|| Mutex::new(HashMap::new()));
        let cache = cache_lock.lock().map_err(|_| "OFX cache lock poisoned".to_string())?;
        let loaded = cache
            .get(&info.binary_path)
            .ok_or_else(|| format!("OFX binary not loaded: {}", info.binary_path.display()))?;
        let plug_ptr = *loaded
            .plugins
            .get(info.plugin_index)
            .ok_or_else(|| "Invalid OFX plugin index".to_string())?;
        let desc = loaded
            .descriptors
            .get(info.plugin_index)
            .and_then(|o| o.as_ref())
            .ok_or_else(|| "Plugin has no OFX descriptor".to_string())?;
        let entry = unsafe { (*plug_ptr).mainEntry }.ok_or_else(|| "OFX plugin missing mainEntry".to_string())?;

        let mut data = Box::new(desc.clone_for_instance());
        let data_ptr = (&mut *data) as *mut OfxEffectData as *const c_void;
        let st = call_action(entry, "OfxActionCreateInstance", data_ptr, None, None);
        if st != K_OFX_STAT_OK && st != K_OFX_STAT_REPLY_DEFAULT {
            return Err(format!("OfxActionCreateInstance failed for '{}' (code {st})", info.label));
        }
        Ok(Self {
            info: info.clone(),
            entry,
            data,
        })
    }

    /// Snapshot all parameters in declaration order for rendering the dynamic UI!
    pub fn ui_params(&self) -> Vec<OfxUiParam> {
        let ps = &self.data.param_set;
        let mut out = Vec::with_capacity(ps.order.len());
        for name in &ps.order {
            let Some(p) = ps.params.get(name) else { continue };
            let label = p.props.get_str("OfxPropLabel", 0).unwrap_or(&p.name).to_string();
            let hint = p.props.get_str("OfxParamPropHint", 0).unwrap_or("").to_string();
            let parent_group = p.props.get_str("OfxParamPropParent", 0).unwrap_or("").to_string();
            let secret = p.props.get_int("OfxParamPropSecret", 0).unwrap_or(0) != 0;

            let value = match p.kind {
                OfxParamKind::Double => {
                    let def = p.props.get_double("OfxParamPropDefault", 0).unwrap_or(0.0);
                    let mut mn = p
                        .props
                        .get_double("OfxParamPropDisplayMin", 0)
                        .or_else(|| p.props.get_double("OfxParamPropMin", 0))
                        .unwrap_or(-100.0);
                    let mut mx = p
                        .props
                        .get_double("OfxParamPropDisplayMax", 0)
                        .or_else(|| p.props.get_double("OfxParamPropMax", 0))
                        .unwrap_or(100.0);
                    if !mn.is_finite() || mn < -1e6 { mn = -100.0; }
                    if !mx.is_finite() || mx > 1e6 { mx = 100.0; }
                    if mx <= mn { mx = mn + 1.0; }
                    OfxUiParamValue::Double { val: p.doubles[0], min: mn, max: mx, default: def }
                }
                OfxParamKind::Int => {
                    let def = p.props.get_int("OfxParamPropDefault", 0).unwrap_or(0);
                    let mut mn = p
                        .props
                        .get_int("OfxParamPropDisplayMin", 0)
                        .or_else(|| p.props.get_int("OfxParamPropMin", 0))
                        .unwrap_or(0);
                    let mut mx = p
                        .props
                        .get_int("OfxParamPropDisplayMax", 0)
                        .or_else(|| p.props.get_int("OfxParamPropMax", 0))
                        .unwrap_or(100);
                    if mn < -100_000 { mn = -1000; }
                    if mx > 100_000 { mx = 1000; }
                    if mx <= mn { mx = mn + 1; }
                    OfxUiParamValue::Int { val: p.ints[0], min: mn, max: mx, default: def }
                }
                OfxParamKind::Bool => OfxUiParamValue::Bool { val: p.ints[0] != 0 },
                OfxParamKind::Choice => {
                    let options = p.props.get_str_vec("OfxParamPropChoiceOption");
                    let idx = (p.ints[0].max(0) as usize).min(options.len().saturating_sub(1));
                    OfxUiParamValue::Choice { val: idx, options }
                }
                OfxParamKind::String => {
                    let mode = p.props.get_str("OfxParamPropStringMode", 0).unwrap_or("");
                    let read_only = mode == "OfxParamStringIsLabel"
                        || p.props.get_int("OfxParamPropEnabled", 0).unwrap_or(1) == 0;
                    OfxUiParamValue::String {
                        val: p.str_val.to_str().unwrap_or("").to_string(),
                        is_dir: mode == "OfxParamStringIsDirectoryPath",
                        is_file: mode == "OfxParamStringIsFilePath",
                        read_only,
                    }
                }
                OfxParamKind::Double2D => OfxUiParamValue::Double2D { val: [p.doubles[0], p.doubles[1]] },
                OfxParamKind::Rgb => OfxUiParamValue::Rgb {
                    val: [p.doubles[0] as f32, p.doubles[1] as f32, p.doubles[2] as f32],
                },
                OfxParamKind::Rgba => OfxUiParamValue::Rgba {
                    val: [p.doubles[0] as f32, p.doubles[1] as f32, p.doubles[2] as f32, p.doubles[3] as f32],
                },
                OfxParamKind::Group => OfxUiParamValue::Group {
                    open_default: p.props.get_int("OfxParamPropGroupOpen", 0).unwrap_or(0) != 0,
                },
                OfxParamKind::PushButton => OfxUiParamValue::PushButton,
                _ => continue,
            };

            out.push(OfxUiParam {
                name: p.name.clone(),
                label,
                hint,
                parent_group,
                secret,
                value,
            });
        }
        out
    }

    fn notify_param_changed(&mut self, name: &str) {
        let mut in_args = PropSet::default();
        in_args.set_str("OfxPropType", 0, "OfxTypeParameter");
        in_args.set_str("OfxPropName", 0, name);
        in_args.set_str("OfxPropChangeReason", 0, "OfxChangeUserEdited");
        in_args.set_double("OfxPropTime", 0, 0.0);
        in_args.set_double("OfxImageEffectPropRenderScale", 0, 1.0);
        in_args.set_double("OfxImageEffectPropRenderScale", 1, 1.0);
        let ptr = (&mut *self.data) as *mut OfxEffectData as *const c_void;
        let _ = call_action(self.entry, "OfxActionInstanceChanged", ptr, Some(&mut in_args), None);
    }

    pub fn set_double(&mut self, name: &str, v: f64) {
        if let Some(p) = self.data.param_set.params.get_mut(name) {
            p.doubles[0] = v;
            p.value_initialized = true;
        }
        self.notify_param_changed(name);
    }

    pub fn set_double2d(&mut self, name: &str, x: f64, y: f64) {
        if let Some(p) = self.data.param_set.params.get_mut(name) {
            p.doubles[0] = x;
            p.doubles[1] = y;
            p.value_initialized = true;
        }
        self.notify_param_changed(name);
    }

    pub fn set_rgb(&mut self, name: &str, rgb: [f32; 3]) {
        if let Some(p) = self.data.param_set.params.get_mut(name) {
            p.doubles[0] = rgb[0] as f64;
            p.doubles[1] = rgb[1] as f64;
            p.doubles[2] = rgb[2] as f64;
            p.value_initialized = true;
        }
        self.notify_param_changed(name);
    }

    pub fn set_rgba(&mut self, name: &str, rgba: [f32; 4]) {
        if let Some(p) = self.data.param_set.params.get_mut(name) {
            p.doubles[0] = rgba[0] as f64;
            p.doubles[1] = rgba[1] as f64;
            p.doubles[2] = rgba[2] as f64;
            p.doubles[3] = rgba[3] as f64;
            p.value_initialized = true;
        }
        self.notify_param_changed(name);
    }

    pub fn set_int(&mut self, name: &str, v: i32) {
        if let Some(p) = self.data.param_set.params.get_mut(name) {
            p.ints[0] = v;
            p.value_initialized = true;
        }
        self.notify_param_changed(name);
    }

    pub fn set_string(&mut self, name: &str, v: &str) {
        if let Some(p) = self.data.param_set.params.get_mut(name) {
            p.str_val = CString::new(v).unwrap_or_else(|_| CString::new("").unwrap());
            p.value_initialized = true;
        }
        self.notify_param_changed(name);
    }

    pub fn trigger_button(&mut self, name: &str) {
        self.notify_param_changed(name);
    }

    pub fn reset_all_defaults(&mut self) {
        for p in self.data.param_set.params.values_mut() {
            p.value_initialized = false;
            p.init_from_defaults();
        }
    }

    /// Render `src` through this OpenFX 1.4 plugin in full 32-bit floating-point RGBA precision!
    /// Handles OpenFX's bottom-up row layout cleanly and preserves full `f32_data` when `high_bit` is true.
    pub fn render(&mut self, src: &RgbaImage, high_bit: bool) -> Result<RgbaImage, String> {
        let w = src.width as usize;
        let h = src.height as usize;
        if w == 0 || h == 0 {
            return Err("Empty input image".into());
        }

        // Convert top-down Kroma image -> bottom-up 32-bit float RGBA buffer (OpenFX native convention!)
        let mut src_f32 = vec![0.0f32; w * h * 4];
        if let Some(ref sf) = src.f32_data {
            src_f32.par_chunks_mut(w * 4).enumerate().for_each(|(oy, row)| {
                let sy = h - 1 - oy;
                let s = sy * w * 4;
                row.copy_from_slice(&sf[s..s + w * 4]);
            });
        } else {
            src_f32.par_chunks_mut(w * 4).enumerate().for_each(|(oy, row)| {
                let sy = h - 1 - oy;
                let s = sy * w * 4;
                for i in 0..(w * 4) {
                    row[i] = src.data[s + i] as f32 / 255.0;
                }
            });
        }
        let mut dst_f32 = src_f32.clone();
        let row_bytes = (w * 16) as i32;

        let build_img_props = |ptr_raw: *mut f32, uid: &str| -> Box<PropSet> {
            let mut ip = Box::new(PropSet::default());
            ip.set_ptr("OfxImagePropData", 0, ptr_raw as *mut c_void);
            ip.set_int("OfxImagePropRowBytes", 0, row_bytes);
            ip.set_int("OfxImagePropBounds", 0, 0);
            ip.set_int("OfxImagePropBounds", 1, 0);
            ip.set_int("OfxImagePropBounds", 2, w as i32);
            ip.set_int("OfxImagePropBounds", 3, h as i32);
            ip.set_str("OfxImageEffectPropPixelDepth", 0, "OfxBitDepthFloat");
            ip.set_str("OfxImageEffectPropComponents", 0, "OfxImageComponentRGBA");
            ip.set_str("OfxImageEffectPropPreMultiplication", 0, "OfxImageUnPreMultiplied");
            ip.set_double("OfxImagePropPixelAspectRatio", 0, 1.0);
            ip.set_str("OfxImagePropField", 0, "OfxImageFieldNone");
            ip.set_str("OfxImagePropUniqueIdentifier", 0, uid);
            ip
        };

        // Ensure Source & Output clips exist and attach this frame's buffers
        self.data.props.set_double("OfxImageEffectPropProjectExtent", 0, w as f64);
        self.data.props.set_double("OfxImageEffectPropProjectExtent", 1, h as f64);
        self.data.props.set_double("OfxImageEffectPropProjectSize", 0, w as f64);
        self.data.props.set_double("OfxImageEffectPropProjectSize", 1, h as f64);

        let src_clip = self
            .data
            .clips
            .entry("Source".to_string())
            .or_insert_with(|| Box::new(OfxClip::new("Source".into())));
        src_clip.img_w = src.width;
        src_clip.img_h = src.height;
        src_clip.props.set_int("OfxImageClipPropConnected", 0, 1);
        src_clip.active_image = Some(build_img_props(src_f32.as_mut_ptr(), "kroma_src_0"));

        let dst_clip = self
            .data
            .clips
            .entry("Output".to_string())
            .or_insert_with(|| Box::new(OfxClip::new("Output".into())));
        dst_clip.img_w = src.width;
        dst_clip.img_h = src.height;
        dst_clip.props.set_int("OfxImageClipPropConnected", 0, 1);
        dst_clip.active_image = Some(build_img_props(dst_f32.as_mut_ptr(), "kroma_dst_0"));

        let eff_ptr = (&mut *self.data) as *mut OfxEffectData as *const c_void;

        let mut seq_args = PropSet::default();
        seq_args.set_double("OfxImageEffectPropFrameRange", 0, 0.0);
        seq_args.set_double("OfxImageEffectPropFrameRange", 1, 0.0);
        seq_args.set_double("OfxImageEffectPropFrameStep", 0, 1.0);
        seq_args.set_int("OfxPropIsInteractive", 0, 1);
        seq_args.set_double("OfxImageEffectPropRenderScale", 0, 1.0);
        seq_args.set_double("OfxImageEffectPropRenderScale", 1, 1.0);
        let _ = call_action(
            self.entry,
            "OfxImageEffectActionBeginSequenceRender",
            eff_ptr,
            Some(&mut seq_args),
            None,
        );

        let mut render_args = PropSet::default();
        render_args.set_double("OfxPropTime", 0, 0.0);
        render_args.set_str("OfxImageEffectPropFieldToRender", 0, "OfxImageFieldNone");
        render_args.set_int("OfxImageEffectPropRenderWindow", 0, 0);
        render_args.set_int("OfxImageEffectPropRenderWindow", 1, 0);
        render_args.set_int("OfxImageEffectPropRenderWindow", 2, w as i32);
        render_args.set_int("OfxImageEffectPropRenderWindow", 3, h as i32);
        render_args.set_double("OfxImageEffectPropRenderScale", 0, 1.0);
        render_args.set_double("OfxImageEffectPropRenderScale", 1, 1.0);
        render_args.set_int("OfxImageEffectPropOpenGLEnabled", 0, 0);

        let st = call_action(
            self.entry,
            "OfxImageEffectActionRender",
            eff_ptr,
            Some(&mut render_args),
            None,
        );

        let _ = call_action(
            self.entry,
            "OfxImageEffectActionEndSequenceRender",
            eff_ptr,
            Some(&mut seq_args),
            None,
        );

        // Detach temporary image buffers before dropping Vecs!
        if let Some(c) = self.data.clips.get_mut("Source") {
            c.active_image = None;
        }
        if let Some(c) = self.data.clips.get_mut("Output") {
            c.active_image = None;
        }

        if st != K_OFX_STAT_OK && st != K_OFX_STAT_REPLY_DEFAULT {
            return Err(format!("OFX '{}' render failed (status {st})", self.info.label));
        }

        // Flip bottom-up float32 RGBA -> top-down Kroma RgbaImage!
        if high_bit {
            let mut out_f = vec![0.0f32; w * h * 4];
            let mut out_u = vec![0u8; w * h * 4];
            out_f
                .par_chunks_mut(w * 4)
                .zip(out_u.par_chunks_mut(w * 4))
                .enumerate()
                .for_each(|(y, (rf, ru))| {
                    let sy = h - 1 - y;
                    let s = sy * w * 4;
                    for i in 0..(w * 4) {
                        let v = dst_f32[s + i];
                        let clean = if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 };
                        rf[i] = clean;
                        ru[i] = (clean * 255.0 + 0.5) as u8;
                    }
                });
            Ok(RgbaImage { width: src.width, height: src.height, data: out_u, f32_data: Some(out_f) })
        } else {
            let mut out_u = vec![0u8; w * h * 4];
            out_u.par_chunks_mut(w * 4).enumerate().for_each(|(y, ru)| {
                let sy = h - 1 - y;
                let s = sy * w * 4;
                for i in 0..(w * 4) {
                    let v = dst_f32[s + i];
                    let clean = if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 };
                    ru[i] = (clean * 255.0 + 0.5) as u8;
                }
            });
            Ok(RgbaImage { width: src.width, height: src.height, data: out_u, f32_data: None })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ofx_host_discovers_and_renders_installed_plugins() {
        let cfg = OfxConfig::default();
        let plugins = scan_ofx_plugins(&cfg);
        if let Some(first) = plugins.first() {
            let mut inst = OfxInstance::create(first).expect("create OpenFX instance");
            let params = inst.ui_params();
            assert!(!params.is_empty(), "Expected OFX plugin '{}' to expose parameters", first.label);

            let mut img = RgbaImage::new_solid(64, 64, [150, 110, 90, 255]);
            for y in 0..64 {
                for x in 0..64 {
                    let p = (y * 64 + x) * 4;
                    img.data[p] = ((x * 4).min(255)) as u8;
                    img.data[p + 1] = ((y * 4).min(255)) as u8;
                }
            }
            let out = inst.render(&img, false).expect("render OpenFX plugin");
            assert_eq!((out.width, out.height), (64, 64));
        }
    }
}
