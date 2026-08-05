use std::{ffi::c_void, sync::Arc};

use shiyong_capture_abi::{CaptureError, CaptureEvent};

#[cfg(windows)]
use {
    libloading::os::windows::{
        LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32, Library,
    },
    shiyong_capture_abi::{
        CAPTURE_ERROR_BUFFER_BYTES, CAPTURE_PLUGIN_ABI_VERSION, CaptureEventCallback,
        CapturePluginAbiVersion, CapturePluginRequest, CapturePluginShutdown, CapturePluginStart,
        CapturePluginVersionHash, MAX_CAPTURE_EVENT_BYTES,
    },
    std::{path::PathBuf, slice},
};

type EventHandler = Arc<dyn Fn(CaptureEvent) + Send + Sync + 'static>;

pub(crate) struct CapturePluginService {
    #[cfg(windows)]
    inner: WindowsCapturePlugin,
}

impl CapturePluginService {
    pub(crate) fn start<F>(callback: F) -> Result<Self, CaptureError>
    where
        F: Fn(CaptureEvent) + Send + Sync + 'static,
    {
        #[cfg(windows)]
        {
            WindowsCapturePlugin::start(Arc::new(callback)).map(|inner| Self { inner })
        }
        #[cfg(not(windows))]
        {
            let _ = callback;
            Err(CaptureError::UnsupportedPlatform)
        }
    }

    pub(crate) fn capture_now(&self) -> Result<(), CaptureError> {
        #[cfg(windows)]
        {
            self.inner.capture_now()
        }
        #[cfg(not(windows))]
        {
            Err(CaptureError::UnsupportedPlatform)
        }
    }

    pub(crate) fn shutdown(&mut self) -> Result<(), CaptureError> {
        #[cfg(windows)]
        {
            self.inner.shutdown()
        }
        #[cfg(not(windows))]
        {
            Ok(())
        }
    }
}

#[cfg(windows)]
struct CallbackContext {
    callback: EventHandler,
}

#[cfg(windows)]
struct WindowsCapturePlugin {
    handle: usize,
    capture_now: CapturePluginRequest,
    shutdown: CapturePluginShutdown,
    _context: Box<CallbackContext>,
    _library: Library,
}

#[cfg(windows)]
impl WindowsCapturePlugin {
    fn start(callback: EventHandler) -> Result<Self, CaptureError> {
        let path = capture_plugin_path()?;
        // SAFETY: The absolute path is selected from the product's own lib
        // directory. The Library remains owned for the complete service life.
        let library = unsafe {
            Library::load_with_flags(
                &path,
                LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32,
            )
        }
        .map_err(|error| CaptureError::Startup(format!("cannot load capture plugin: {error}")))?;

        // SAFETY: Each copied function pointer is validated against the shared
        // ABI version before any stateful plugin operation is invoked.
        let abi_version: CapturePluginAbiVersion = unsafe {
            *library
                .get(b"shiyong_capture_abi_version\0")
                .map_err(|_| incompatible("ABI marker is missing"))?
        };
        if unsafe { abi_version() } != CAPTURE_PLUGIN_ABI_VERSION {
            return Err(incompatible("ABI version does not match"));
        }
        let version_hash: CapturePluginVersionHash = unsafe {
            *library
                .get(b"shiyong_capture_version_hash\0")
                .map_err(|_| incompatible("product version marker is missing"))?
        };
        if unsafe { version_hash() }
            != shiyong_capture_abi::version_hash(env!("CARGO_PKG_VERSION").as_bytes())
        {
            return Err(incompatible("product version does not match"));
        }
        let start: CapturePluginStart = unsafe {
            *library
                .get(b"shiyong_capture_start\0")
                .map_err(|_| incompatible("start procedure is missing"))?
        };
        let capture_now: CapturePluginRequest = unsafe {
            *library
                .get(b"shiyong_capture_now\0")
                .map_err(|_| incompatible("capture procedure is missing"))?
        };
        let shutdown: CapturePluginShutdown = unsafe {
            *library
                .get(b"shiyong_capture_shutdown\0")
                .map_err(|_| incompatible("shutdown procedure is missing"))?
        };

        let mut context = Box::new(CallbackContext { callback });
        let context_pointer = (&mut *context as *mut CallbackContext).cast::<c_void>();
        let mut error_buffer = [0_u8; CAPTURE_ERROR_BUFFER_BYTES];
        let handle = unsafe {
            start(
                Some(capture_event_callback as CaptureEventCallback),
                context_pointer,
                error_buffer.as_mut_ptr(),
                error_buffer.len(),
            )
        };
        if handle.is_null() {
            return Err(CaptureError::Startup(read_error_buffer(&error_buffer)));
        }

        Ok(Self {
            handle: handle as usize,
            capture_now,
            shutdown,
            _context: context,
            _library: library,
        })
    }

    fn capture_now(&self) -> Result<(), CaptureError> {
        if self.handle == 0 {
            return Err(CaptureError::Unavailable(
                "capture plugin is not running".to_owned(),
            ));
        }
        let status = unsafe { (self.capture_now)(self.handle as *mut c_void) };
        (status == 0).then_some(()).ok_or_else(|| {
            CaptureError::Unavailable(format!("capture plugin rejected request ({status})"))
        })
    }

    fn shutdown(&mut self) -> Result<(), CaptureError> {
        if self.handle == 0 {
            return Ok(());
        }
        let handle = std::mem::take(&mut self.handle);
        let status = unsafe { (self.shutdown)(handle as *mut c_void) };
        (status == 0).then_some(()).ok_or_else(|| {
            CaptureError::Shutdown(format!("capture plugin shutdown failed ({status})"))
        })
    }
}

#[cfg(windows)]
impl Drop for WindowsCapturePlugin {
    fn drop(&mut self) {
        let _ = self.shutdown();
    }
}

#[cfg(windows)]
unsafe extern "system" fn capture_event_callback(
    bytes: *const u8,
    length: usize,
    context: *mut c_void,
) {
    if bytes.is_null() || context.is_null() || length == 0 || length > MAX_CAPTURE_EVENT_BYTES {
        return;
    }
    // SAFETY: The plugin calls synchronously with a valid event byte slice and
    // the host owns the context until plugin shutdown has joined its workers.
    let encoded = unsafe { slice::from_raw_parts(bytes, length) };
    let Ok(event) = serde_json::from_slice::<CaptureEvent>(encoded) else {
        return;
    };
    let callback = unsafe { &*(context.cast::<CallbackContext>()) }
        .callback
        .clone();
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| callback(event)));
}

#[cfg(windows)]
fn capture_plugin_path() -> Result<PathBuf, CaptureError> {
    if let Some(path) = std::env::var_os("SHIYONG_CAPTURE_PLUGIN") {
        let path = PathBuf::from(path);
        return path
            .is_file()
            .then_some(path)
            .ok_or(CaptureError::PluginMissing);
    }
    let executable = std::env::current_exe()
        .map_err(|error| CaptureError::Startup(format!("cannot locate executable: {error}")))?;
    let Some(directory) = executable.parent() else {
        return Err(CaptureError::PluginMissing);
    };
    [
        directory.join("lib").join("shiyong-capture.dll"),
        directory.join("shiyong-capture.dll"),
        directory.join("shiyong_capture.dll"),
    ]
    .into_iter()
    .find(|path| path.is_file())
    .ok_or(CaptureError::PluginMissing)
}

#[cfg(windows)]
fn incompatible(message: &str) -> CaptureError {
    CaptureError::PluginIncompatible(message.to_owned())
}

#[cfg(windows)]
fn read_error_buffer(buffer: &[u8]) -> String {
    let end = buffer
        .iter()
        .position(|byte| *byte == 0)
        .unwrap_or(buffer.len());
    let value = String::from_utf8_lossy(&buffer[..end]).trim().to_owned();
    if value.is_empty() {
        "capture plugin did not provide an error detail".to_owned()
    } else {
        value
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn empty_error_buffer_has_content_free_fallback() {
        assert_eq!(
            read_error_buffer(&[0; 8]),
            "capture plugin did not provide an error detail"
        );
    }
}
