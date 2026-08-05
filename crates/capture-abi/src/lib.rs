//! Stable, platform-neutral contract shared by the desktop runtime and the
//! optional Windows capture plugin.

use std::ffi::c_void;

use serde::{Deserialize, Serialize};
use thiserror::Error;

pub const CAPTURE_PLUGIN_ABI_VERSION: u32 = 1;
pub const MAX_CAPTURE_EVENT_BYTES: usize = 2 * 1024 * 1024;
pub const CAPTURE_ERROR_BUFFER_BYTES: usize = 512;

pub type CaptureEventCallback = unsafe extern "system" fn(*const u8, usize, *mut c_void);
pub type CapturePluginAbiVersion = unsafe extern "system" fn() -> u32;
pub type CapturePluginVersionHash = unsafe extern "system" fn() -> u64;
pub type CapturePluginStart = unsafe extern "system" fn(
    Option<CaptureEventCallback>,
    *mut c_void,
    *mut u8,
    usize,
) -> *mut c_void;
pub type CapturePluginRequest = unsafe extern "system" fn(*mut c_void) -> i32;
pub type CapturePluginShutdown = unsafe extern "system" fn(*mut c_void) -> i32;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum CaptureEvent {
    Selection {
        selection: CapturedSelection,
        trigger: CaptureTrigger,
    },
    Cleared {
        trigger: CaptureTrigger,
    },
    Unavailable {
        reason: CaptureFailureReason,
        trigger: CaptureTrigger,
        diagnostics: CaptureUnavailableDiagnostics,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum CaptureTrigger {
    Pointer,
    Shortcut,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum CaptureMethod {
    Uia,
    NativeEdit,
    Ia2,
    Ocr,
    ControlledCopy,
}

/// Content-free reason describing why a selection could not be captured.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum CaptureFailureReason {
    ProtectedText,
    UnsupportedControl,
    SelectionNotReady,
    SelectionTooLarge,
    TargetUnavailable,
    ProviderUnavailable,
}

/// Content-free structural context for an unavailable capture attempt.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct CaptureUnavailableDiagnostics {
    pub backend: CaptureBackend,
    pub stage: CaptureDiagnosticStage,
    pub attempts: u8,
    pub candidates_seen: u8,
    pub candidates_allowed: u8,
    pub candidates_skipped: u8,
    pub patterns_found: u8,
    pub native_candidates: u8,
    pub provider_failures: u8,
    pub not_ready_observations: u8,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub enum CaptureBackend {
    #[default]
    Targeting,
    Uia,
    NativeEdit,
    Ia2,
    ControlledCopy,
    Mixed,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub enum CaptureDiagnosticStage {
    TargetUnavailable,
    AllCandidatesPolicySkipped,
    AllowedCandidatesWithoutTextPattern,
    TextPatternProviderFailed,
    TextPatternSelectionNotReady,
    NativeProviderFailed,
    NativeSelectionNotReady,
    DescendantSearchExhausted,
    Ia2HelperUnavailable,
    Ia2TimedOut,
    Ia2InterfaceUnavailable,
    Ia2CrossNodeUnsupported,
    Ia2SelectionNotReady,
    Ia2ProviderFailed,
    Ia2ProtocolError,
    Ia2SecurityStateUnavailable,
    Ia2TargetChanged,
    OcrUnavailable,
    OcrInvalidRegion,
    OcrCaptureFailed,
    OcrRecognitionFailed,
    OcrNoText,
    CopyBusy,
    CopySnapshotUnsupported,
    CopyInputFailed,
    CopyTimedOut,
    CopyNoText,
    CopyRestoreBusy,
    CopyRestoreSuperseded,
    CopyRestoreWriteFailed,
    CopySecurityUnavailable,
    ProtectedText,
    SelectionTooLarge,
    #[default]
    Other,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CapturedSelection {
    /// Provider text is preserved exactly. Local OCR text only normalizes line
    /// endings and surrounding whitespace and remains editable before saving.
    pub text: String,
    pub method: CaptureMethod,
    pub source_app: Option<String>,
    /// Transient local-only metadata. It must never be sent to AI or diagnostics.
    pub source_executable_path: Option<String>,
    pub source_title: Option<String>,
    pub mouse_x: i32,
    pub mouse_y: i32,
    pub anchor_x: i32,
    pub anchor_y: i32,
    pub selection_rects: Vec<ScreenRect>,
    pub work_area: Option<ScreenRect>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct ScreenRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl ScreenRect {
    pub fn right(self) -> f64 {
        self.x + self.width
    }

    pub fn bottom(self) -> f64 {
        self.y + self.height
    }
}

#[derive(Debug, Error)]
pub enum CaptureError {
    #[error("selection capture is only available on Windows")]
    UnsupportedPlatform,
    #[error("optional selection capture plugin is not installed")]
    PluginMissing,
    #[error("selection capture plugin is incompatible: {0}")]
    PluginIncompatible(String),
    #[error("failed to start selection capture: {0}")]
    Startup(String),
    #[error("failed to stop selection capture cleanly: {0}")]
    Shutdown(String),
    #[error("selection capture is temporarily unavailable: {0}")]
    Unavailable(String),
}

pub const fn version_hash(version: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    let mut index = 0;
    while index < version.len() {
        hash ^= version[index] as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        index += 1;
    }
    hash
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capture_event_json_roundtrip_preserves_original_text() {
        let event = CaptureEvent::Selection {
            selection: CapturedSelection {
                text: "  exact\r\ntext  ".to_owned(),
                method: CaptureMethod::Uia,
                source_app: Some("Test".to_owned()),
                source_executable_path: None,
                source_title: None,
                mouse_x: 1,
                mouse_y: 2,
                anchor_x: 3,
                anchor_y: 4,
                selection_rects: Vec::new(),
                work_area: None,
            },
            trigger: CaptureTrigger::Pointer,
        };
        let encoded = serde_json::to_vec(&event).unwrap();
        let decoded: CaptureEvent = serde_json::from_slice(&encoded).unwrap();
        assert_eq!(decoded, event);
    }
}
