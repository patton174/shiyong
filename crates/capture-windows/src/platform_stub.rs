use crate::{CaptureError, EventCallback};

pub(crate) struct PlatformService;

impl PlatformService {
    pub(crate) fn start(_callback: EventCallback) -> Result<Self, CaptureError> {
        Err(CaptureError::UnsupportedPlatform)
    }

    pub(crate) fn shutdown(&mut self) -> Result<(), CaptureError> {
        Ok(())
    }

    pub(crate) fn capture_now(&self) -> Result<(), CaptureError> {
        Err(CaptureError::UnsupportedPlatform)
    }
}
