//! Windows selection capture independent of any UI framework.
//!
//! The service listens for global left-button releases, resolves the current
//! UI Automation text selection on a dedicated COM thread, and reports only
//! structured events through the caller-provided callback.

use std::sync::Arc;

pub use shiyong_capture_abi::{
    CaptureBackend, CaptureDiagnosticStage, CaptureError, CaptureEvent, CaptureFailureReason,
    CaptureMethod, CaptureTrigger, CaptureUnavailableDiagnostics, CapturedSelection, ScreenRect,
};

#[cfg(windows)]
mod controlled_copy;
#[cfg(windows)]
mod ia2;
#[cfg(windows)]
mod ocr;
#[cfg(windows)]
mod platform;
#[cfg(not(windows))]
mod platform_stub;

type EventCallback = Arc<dyn Fn(CaptureEvent) + Send + Sync + 'static>;

/// Internal executable entry point for the isolated IA2 helper process.
///
/// This is public only so the desktop package can compile the helper binary;
/// applications should use [`CaptureService`] instead.
#[doc(hidden)]
pub fn run_ia2_helper_stdio() -> i32 {
    #[cfg(windows)]
    {
        ia2::run_helper_stdio()
    }
    #[cfg(not(windows))]
    {
        1
    }
}

pub struct CaptureService {
    #[cfg(windows)]
    inner: platform::PlatformService,
    #[cfg(not(windows))]
    inner: platform_stub::PlatformService,
}

impl CaptureService {
    pub fn start<F>(callback: F) -> Result<Self, CaptureError>
    where
        F: Fn(CaptureEvent) + Send + Sync + 'static,
    {
        let callback: EventCallback = Arc::new(callback);

        #[cfg(windows)]
        let inner = platform::PlatformService::start(callback)?;
        #[cfg(not(windows))]
        let inner = platform_stub::PlatformService::start(callback)?;

        Ok(Self { inner })
    }

    /// Stops both native threads. Calling this more than once is harmless.
    pub fn shutdown(&mut self) -> Result<(), CaptureError> {
        self.inner.shutdown()
    }

    /// Requests an immediate focused-element capture without blocking for it.
    ///
    /// The resulting event is delivered through the callback passed to
    /// [`CaptureService::start`].
    pub fn capture_now(&self) -> Result<(), CaptureError> {
        self.inner.capture_now()
    }
}

impl Drop for CaptureService {
    fn drop(&mut self) {
        let _ = self.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn screen_rect_edges_are_derived_without_rounding() {
        let rect = ScreenRect {
            x: -12.5,
            y: 20.25,
            width: 100.75,
            height: 18.5,
        };

        assert_eq!(rect.right(), 88.25);
        assert_eq!(rect.bottom(), 38.75);
    }

    #[cfg(not(windows))]
    #[test]
    fn unsupported_platform_is_reported() {
        let result = CaptureService::start(|_| {});
        assert!(matches!(result, Err(CaptureError::UnsupportedPlatform)));
    }
}
