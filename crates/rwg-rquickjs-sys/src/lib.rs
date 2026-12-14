#![allow(non_upper_case_globals)]
#![allow(non_camel_case_types)]
#![allow(non_snake_case)]
#![allow(clippy::unreadable_literal)]
#![allow(clippy::missing_safety_doc)]
#![allow(clippy::upper_case_acronyms)]
#![allow(clippy::uninlined_format_args)]
#![no_std]

use ::core::ptr;

/// Common error message for converting between C `size_t` and Rust `usize`;
pub const SIZE_T_ERROR: &str =
    "conversion between C type 'size_t' and Rust type 'usize' overflowed.";

include!(concat!(env!("OUT_DIR"), "/bindings.rs"));

#[cfg(not(feature = "bindgen"))]
include!(concat!("bindings/", bindings_env!("TARGET"), ".rs"));

#[cfg(target_pointer_width = "64")]
include!("inlines/ptr_64.rs");

#[cfg(target_pointer_width = "32")]
include!("inlines/ptr_32_nan_boxing.rs");

include!("inlines/common.rs");

// rwg extensions are target-independent; keep upstream generated bindings intact.
pub const JS_EVAL_FLAG_NO_MODULE_RESOLVE: u32 = 1 << 8;
pub const JS_READ_OBJ_NO_MODULE_RESOLVE: u32 = 1 << 4;
unsafe extern "C" {
    pub fn JS_SetModuleName(
        ctx: *mut JSContext,
        module: *mut JSModuleDef,
        name: *const core::ffi::c_char,
    ) -> core::ffi::c_int;
    pub fn JS_SetStaticModulesOnly(ctx: *mut JSContext, enabled: bool);
    pub fn JS_GetModuleRequests(ctx: *mut JSContext, module: *mut JSModuleDef) -> JSValue;
    pub fn JS_ResolveModuleGraph(
        ctx: *mut JSContext,
        module: *mut JSModuleDef,
    ) -> ::core::ffi::c_int;
}
