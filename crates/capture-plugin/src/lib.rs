//! Windows capture plugin boundary.
//!
//! Only C-compatible functions cross the DLL boundary. Capture events are
//! serialized with the versioned `shiyong-capture-abi` schema so no Rust
//! allocation or trait object is owned by two modules.

use std::{ffi::c_void, panic::AssertUnwindSafe, ptr, slice};

use shiyong_capture_abi::{
    CAPTURE_PLUGIN_ABI_VERSION, CaptureEventCallback, CapturePluginShutdown,
};
use shiyong_capture_windows::CaptureService;

// Keep the exported callback implementation deliberately content-blind: event
// bytes are handed directly to the host and are never logged by this plugin.
struct PluginService {
    service: CaptureService,
}

#[unsafe(no_mangle)]
pub extern "system" fn shiyong_capture_abi_version() -> u32 {
    CAPTURE_PLUGIN_ABI_VERSION
}

#[unsafe(no_mangle)]
pub extern "system" fn shiyong_capture_version_hash() -> u64 {
    shiyong_capture_abi::version_hash(env!("CARGO_PKG_VERSION").as_bytes())
}

#[unsafe(no_mangle)]
/// Starts the capture service and returns an opaque handle owned by the caller.
///
/// # Safety
///
/// `callback` and `context` must remain valid until shutdown completes. When
/// non-null, `error_buffer` must point to `error_capacity` writable bytes.
pub unsafe extern "system" fn shiyong_capture_start(
    callback: Option<CaptureEventCallback>,
    context: *mut c_void,
    error_buffer: *mut u8,
    error_capacity: usize,
) -> *mut c_void {
    let Some(callback) = callback else {
        unsafe { write_error(error_buffer, error_capacity, "capture callback is missing") };
        return ptr::null_mut();
    };

    let context = context as usize;
    let result = std::panic::catch_unwind(AssertUnwindSafe(|| {
        CaptureService::start(move |event| {
            let Ok(encoded) = serde_json::to_vec(&event) else {
                return;
            };
            // SAFETY: The host guarantees the callback and context remain valid
            // until `shiyong_capture_shutdown` has joined capture threads.
            unsafe { callback(encoded.as_ptr(), encoded.len(), context as *mut c_void) };
        })
    }));

    match result {
        Ok(Ok(service)) => Box::into_raw(Box::new(PluginService { service })).cast(),
        Ok(Err(error)) => {
            unsafe { write_error(error_buffer, error_capacity, &error.to_string()) };
            ptr::null_mut()
        }
        Err(_) => {
            unsafe { write_error(error_buffer, error_capacity, "capture startup panicked") };
            ptr::null_mut()
        }
    }
}

#[unsafe(no_mangle)]
/// Requests one focused-element capture through an existing service.
///
/// # Safety
///
/// `service` must be a live handle returned by `shiyong_capture_start` that has
/// not already been passed to `shiyong_capture_shutdown`.
pub unsafe extern "system" fn shiyong_capture_now(service: *mut c_void) -> i32 {
    let Some(service) = (unsafe { service.cast::<PluginService>().as_ref() }) else {
        return 1;
    };
    std::panic::catch_unwind(AssertUnwindSafe(|| service.service.capture_now()))
        .ok()
        .and_then(Result::ok)
        .map_or(2, |()| 0)
}

#[unsafe(no_mangle)]
/// Stops the capture service and releases its opaque handle.
///
/// # Safety
///
/// A non-null `service` must be a unique live handle returned by
/// `shiyong_capture_start`. It must be passed to this function at most once.
pub unsafe extern "system" fn shiyong_capture_shutdown(service: *mut c_void) -> i32 {
    if service.is_null() {
        return 0;
    }
    // SAFETY: A successful start returns one unique Box pointer and the host
    // calls shutdown at most once for that pointer.
    let mut service = unsafe { Box::from_raw(service.cast::<PluginService>()) };
    std::panic::catch_unwind(AssertUnwindSafe(|| service.service.shutdown()))
        .ok()
        .and_then(Result::ok)
        .map_or(2, |()| 0)
}

unsafe fn write_error(buffer: *mut u8, capacity: usize, message: &str) {
    if buffer.is_null() || capacity == 0 {
        return;
    }
    let bytes = message.as_bytes();
    let copy_len = bytes.len().min(capacity.saturating_sub(1));
    // SAFETY: The host supplied a writable buffer with `capacity` bytes.
    let destination = unsafe { slice::from_raw_parts_mut(buffer, capacity) };
    destination[..copy_len].copy_from_slice(&bytes[..copy_len]);
    destination[copy_len] = 0;
}

// Compile-time checks keep the exported call shapes aligned with the ABI crate.
const _: shiyong_capture_abi::CapturePluginStart = shiyong_capture_start;
const _: shiyong_capture_abi::CapturePluginRequest = shiyong_capture_now;
const _: CapturePluginShutdown = shiyong_capture_shutdown;
