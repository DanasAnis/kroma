//! Exact OpenFX 1.4 C ABI declarations (`#[repr(C)]`).

#![allow(non_camel_case_types, non_snake_case, dead_code)]

use std::ffi::{c_char, c_double, c_int, c_uint, c_void};

pub type OfxStatus = c_int;
pub type OfxTime = c_double;
pub type OfxPropertySetHandle = *mut c_void;
pub type OfxImageEffectHandle = *mut c_void;
pub type OfxParamSetHandle = *mut c_void;
pub type OfxParamHandle = *mut c_void;
pub type OfxImageClipHandle = *mut c_void;
pub type OfxImageMemoryHandle = *mut c_void;
pub type OfxMutexHandle = *mut c_void;

pub const K_OFX_STAT_OK: OfxStatus = 0;
pub const K_OFX_STAT_FAILED: OfxStatus = 1;
pub const K_OFX_STAT_ERR_UNKNOWN: OfxStatus = 4;
pub const K_OFX_STAT_ERR_UNSUPPORTED: OfxStatus = 5;
pub const K_OFX_STAT_ERR_BAD_HANDLE: OfxStatus = 6;
pub const K_OFX_STAT_ERR_BAD_INDEX: OfxStatus = 7;
pub const K_OFX_STAT_ERR_VALUE: OfxStatus = 8;
pub const K_OFX_STAT_REPLY_DEFAULT: OfxStatus = 14;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct OfxRectI {
    pub x1: c_int,
    pub y1: c_int,
    pub x2: c_int,
    pub y2: c_int,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct OfxRectD {
    pub x1: c_double,
    pub y1: c_double,
    pub x2: c_double,
    pub y2: c_double,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct OfxRangeD {
    pub min: c_double,
    pub max: c_double,
}

pub type OfxPluginEntryPoint = unsafe extern "C" fn(
    action: *const c_char,
    handle: *const c_void,
    inArgs: OfxPropertySetHandle,
    outArgs: OfxPropertySetHandle,
) -> OfxStatus;

#[repr(C)]
pub struct OfxHost {
    pub host: OfxPropertySetHandle,
    pub fetchSuite: Option<
        unsafe extern "C" fn(
            host: OfxPropertySetHandle,
            suiteName: *const c_char,
            suiteVersion: c_int,
        ) -> *const c_void,
    >,
}
unsafe impl Sync for OfxHost {}

#[repr(C)]
pub struct OfxPlugin {
    pub pluginApi: *const c_char,
    pub apiVersion: c_int,
    pub pluginIdentifier: *const c_char,
    pub pluginVersionMajor: c_uint,
    pub pluginVersionMinor: c_uint,
    pub setHost: Option<unsafe extern "C" fn(host: *mut OfxHost)>,
    pub mainEntry: Option<OfxPluginEntryPoint>,
}

#[repr(C)]
pub struct OfxPropertySuiteV1 {
    pub propSetPointer: Option<unsafe extern "C" fn(OfxPropertySetHandle, *const c_char, c_int, *mut c_void) -> OfxStatus>,
    pub propSetString: Option<unsafe extern "C" fn(OfxPropertySetHandle, *const c_char, c_int, *const c_char) -> OfxStatus>,
    pub propSetDouble: Option<unsafe extern "C" fn(OfxPropertySetHandle, *const c_char, c_int, c_double) -> OfxStatus>,
    pub propSetInt: Option<unsafe extern "C" fn(OfxPropertySetHandle, *const c_char, c_int, c_int) -> OfxStatus>,
    pub propSetPointerN: Option<unsafe extern "C" fn(OfxPropertySetHandle, *const c_char, c_int, *const *mut c_void) -> OfxStatus>,
    pub propSetStringN: Option<unsafe extern "C" fn(OfxPropertySetHandle, *const c_char, c_int, *const *const c_char) -> OfxStatus>,
    pub propSetDoubleN: Option<unsafe extern "C" fn(OfxPropertySetHandle, *const c_char, c_int, *const c_double) -> OfxStatus>,
    pub propSetIntN: Option<unsafe extern "C" fn(OfxPropertySetHandle, *const c_char, c_int, *const c_int) -> OfxStatus>,
    pub propGetPointer: Option<unsafe extern "C" fn(OfxPropertySetHandle, *const c_char, c_int, *mut *mut c_void) -> OfxStatus>,
    pub propGetString: Option<unsafe extern "C" fn(OfxPropertySetHandle, *const c_char, c_int, *mut *mut c_char) -> OfxStatus>,
    pub propGetDouble: Option<unsafe extern "C" fn(OfxPropertySetHandle, *const c_char, c_int, *mut c_double) -> OfxStatus>,
    pub propGetInt: Option<unsafe extern "C" fn(OfxPropertySetHandle, *const c_char, c_int, *mut c_int) -> OfxStatus>,
    pub propGetPointerN: Option<unsafe extern "C" fn(OfxPropertySetHandle, *const c_char, c_int, *mut *mut c_void) -> OfxStatus>,
    pub propGetStringN: Option<unsafe extern "C" fn(OfxPropertySetHandle, *const c_char, c_int, *mut *mut c_char) -> OfxStatus>,
    pub propGetDoubleN: Option<unsafe extern "C" fn(OfxPropertySetHandle, *const c_char, c_int, *mut c_double) -> OfxStatus>,
    pub propGetIntN: Option<unsafe extern "C" fn(OfxPropertySetHandle, *const c_char, c_int, *mut c_int) -> OfxStatus>,
    pub propReset: Option<unsafe extern "C" fn(OfxPropertySetHandle, *const c_char) -> OfxStatus>,
    pub propGetDimension: Option<unsafe extern "C" fn(OfxPropertySetHandle, *const c_char, *mut c_int) -> OfxStatus>,
}
unsafe impl Sync for OfxPropertySuiteV1 {}

#[repr(C)]
pub struct OfxParameterSuiteV1 {
    pub paramDefine: Option<unsafe extern "C" fn(OfxParamSetHandle, *const c_char, *const c_char, *mut OfxPropertySetHandle) -> OfxStatus>,
    pub paramGetHandle: Option<unsafe extern "C" fn(OfxParamSetHandle, *const c_char, *mut OfxParamHandle, *mut OfxPropertySetHandle) -> OfxStatus>,
    pub paramSetGetPropertySet: Option<unsafe extern "C" fn(OfxParamSetHandle, *mut OfxPropertySetHandle) -> OfxStatus>,
    pub paramGetPropertySet: Option<unsafe extern "C" fn(OfxParamHandle, *mut OfxPropertySetHandle) -> OfxStatus>,
    pub paramGetValue: *const c_void,
    pub paramGetValueAtTime: *const c_void,
    pub paramGetDerivative: *const c_void,
    pub paramGetIntegral: *const c_void,
    pub paramSetValue: *const c_void,
    pub paramSetValueAtTime: *const c_void,
    pub paramGetNumKeys: Option<unsafe extern "C" fn(OfxParamHandle, *mut c_uint) -> OfxStatus>,
    pub paramGetKeyTime: Option<unsafe extern "C" fn(OfxParamHandle, c_uint, *mut OfxTime) -> OfxStatus>,
    pub paramGetKeyIndex: Option<unsafe extern "C" fn(OfxParamHandle, OfxTime, c_int, *mut c_int) -> OfxStatus>,
    pub paramDeleteKey: Option<unsafe extern "C" fn(OfxParamHandle, OfxTime) -> OfxStatus>,
    pub paramDeleteAllKeys: Option<unsafe extern "C" fn(OfxParamHandle) -> OfxStatus>,
    pub paramCopy: Option<unsafe extern "C" fn(OfxParamHandle, OfxParamHandle, OfxTime, *const OfxRangeD) -> OfxStatus>,
    pub paramEditBegin: Option<unsafe extern "C" fn(OfxParamSetHandle, *const c_char) -> OfxStatus>,
    pub paramEditEnd: Option<unsafe extern "C" fn(OfxParamSetHandle) -> OfxStatus>,
}
unsafe impl Send for OfxParameterSuiteV1 {}
unsafe impl Sync for OfxParameterSuiteV1 {}

#[repr(C)]
pub struct OfxImageEffectSuiteV1 {
    pub getPropertySet: Option<unsafe extern "C" fn(OfxImageEffectHandle, *mut OfxPropertySetHandle) -> OfxStatus>,
    pub getParamSet: Option<unsafe extern "C" fn(OfxImageEffectHandle, *mut OfxParamSetHandle) -> OfxStatus>,
    pub clipDefine: Option<unsafe extern "C" fn(OfxImageEffectHandle, *const c_char, *mut OfxPropertySetHandle) -> OfxStatus>,
    pub clipGetHandle: Option<unsafe extern "C" fn(OfxImageEffectHandle, *const c_char, *mut OfxImageClipHandle, *mut OfxPropertySetHandle) -> OfxStatus>,
    pub clipGetPropertySet: Option<unsafe extern "C" fn(OfxImageClipHandle, *mut OfxPropertySetHandle) -> OfxStatus>,
    pub clipGetImage: Option<unsafe extern "C" fn(OfxImageClipHandle, OfxTime, *const OfxRectD, *mut OfxPropertySetHandle) -> OfxStatus>,
    pub clipReleaseImage: Option<unsafe extern "C" fn(OfxPropertySetHandle) -> OfxStatus>,
    pub clipGetRegionOfDefinition: Option<unsafe extern "C" fn(OfxImageClipHandle, OfxTime, *mut OfxRectD) -> OfxStatus>,
    pub abort: Option<unsafe extern "C" fn(OfxImageEffectHandle) -> c_int>,
    pub imageMemoryAlloc: Option<unsafe extern "C" fn(OfxImageEffectHandle, usize, *mut OfxImageMemoryHandle) -> OfxStatus>,
    pub imageMemoryFree: Option<unsafe extern "C" fn(OfxImageMemoryHandle) -> OfxStatus>,
    pub imageMemoryLock: Option<unsafe extern "C" fn(OfxImageMemoryHandle, *mut *mut c_void) -> OfxStatus>,
    pub imageMemoryUnlock: Option<unsafe extern "C" fn(OfxImageMemoryHandle) -> OfxStatus>,
}
unsafe impl Sync for OfxImageEffectSuiteV1 {}

pub type OfxThreadFunctionV1 = unsafe extern "C" fn(threadIndex: c_uint, threadMax: c_uint, customArg: *mut c_void);

#[repr(C)]
pub struct OfxMultiThreadSuiteV1 {
    pub multiThread: Option<unsafe extern "C" fn(Option<OfxThreadFunctionV1>, c_uint, *mut c_void) -> OfxStatus>,
    pub multiThreadNumCPUs: Option<unsafe extern "C" fn(*mut c_uint) -> OfxStatus>,
    pub multiThreadIndex: Option<unsafe extern "C" fn(*mut c_uint) -> OfxStatus>,
    pub multiThreadIsSpawnedThread: Option<unsafe extern "C" fn() -> c_int>,
    pub mutexCreate: Option<unsafe extern "C" fn(*mut OfxMutexHandle, c_int) -> OfxStatus>,
    pub mutexDestroy: Option<unsafe extern "C" fn(OfxMutexHandle) -> OfxStatus>,
    pub mutexLock: Option<unsafe extern "C" fn(OfxMutexHandle) -> OfxStatus>,
    pub mutexUnLock: Option<unsafe extern "C" fn(OfxMutexHandle) -> OfxStatus>,
    pub mutexTryLock: Option<unsafe extern "C" fn(OfxMutexHandle) -> OfxStatus>,
}
unsafe impl Sync for OfxMultiThreadSuiteV1 {}

#[repr(C)]
pub struct OfxMemorySuiteV1 {
    pub memoryAlloc: Option<unsafe extern "C" fn(*mut c_void, usize, *mut *mut c_void) -> OfxStatus>,
    pub memoryFree: Option<unsafe extern "C" fn(*mut c_void) -> OfxStatus>,
}
unsafe impl Sync for OfxMemorySuiteV1 {}

#[repr(C)]
pub struct OfxMessageSuiteV1 {
    pub message: *const c_void,
}
unsafe impl Send for OfxMessageSuiteV1 {}
unsafe impl Sync for OfxMessageSuiteV1 {}

extern "C" {
    pub fn kroma_ofx_param_get_value(param: *mut c_void, ...) -> OfxStatus;
    pub fn kroma_ofx_param_get_value_at_time(param: *mut c_void, time: c_double, ...) -> OfxStatus;
    pub fn kroma_ofx_param_get_derivative(param: *mut c_void, time: c_double, ...) -> OfxStatus;
    pub fn kroma_ofx_param_get_integral(param: *mut c_void, t1: c_double, t2: c_double, ...) -> OfxStatus;
    pub fn kroma_ofx_param_set_value(param: *mut c_void, ...) -> OfxStatus;
    pub fn kroma_ofx_param_set_value_at_time(param: *mut c_void, time: c_double, ...) -> OfxStatus;
    pub fn kroma_ofx_message(
        handle: *mut c_void,
        msg_type: *const c_char,
        msg_id: *const c_char,
        fmt: *const c_char,
        ...
    ) -> OfxStatus;
}
